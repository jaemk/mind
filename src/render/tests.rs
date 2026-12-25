#![cfg(test)]

use super::*;

// --- helpers ---

fn plain() -> OutputCtx {
    OutputCtx::compute(false, false, false, false, false)
}

fn rich() -> OutputCtx {
    OutputCtx::compute(false, false, true, false, true)
}

// ==========================================================================
// compute truth table
// ==========================================================================

/// All five inputs true -> color and unicode are true.
/// The check every `--json` document passes through finds a value that a script
/// would have to spell another way, however deep it is.
// spec: CLI-309
#[test]
fn a_document_with_an_unhyphenated_token_is_caught() {
    let good = serde_json::json!({
        "schema": 1, "action": "auto-update-run", "outcome": "ok",
        "target": "a_b c", "duration_ms": 3,
        "skipped": [{"source": "github.com/o/r_s", "reason": "source-not-allowed"}],
    });
    assert_eq!(misspelled_token(&good), None);
    for bad in [
        "source_not_allowed",
        "auto-update run",
        "Skipped",
        "",
        "a--b",
    ] {
        for field in ["action", "outcome", "reason", "kind"] {
            let nested = serde_json::json!({"schema": 1, "skipped": [{field: bad}]});
            assert_eq!(misspelled_token(&nested), Some(bad), "{nested}");
        }
    }
}

#[test]
fn compute_all_true_yields_rich() {
    let ctx = OutputCtx::compute(false, false, true, false, true);
    assert!(ctx.color, "color should be true when all conditions met");
    assert!(
        ctx.unicode,
        "unicode should be true when all conditions met"
    );
    assert!(!ctx.json);
}

/// json=true disables color and unicode even when everything else permits it.
#[test]
fn compute_json_disables_color() {
    let ctx = OutputCtx::compute(true, false, true, false, true);
    assert!(!ctx.color, "json disables color");
    assert!(!ctx.unicode, "json disables unicode");
    assert!(ctx.json);
}

/// ascii=true disables color and unicode even when everything else permits it.
#[test]
fn compute_ascii_disables_color() {
    let ctx = OutputCtx::compute(false, true, true, false, true);
    assert!(!ctx.color, "ascii flag disables color");
    assert!(!ctx.unicode, "ascii flag disables unicode");
}

/// is_tty=false disables color and unicode.
#[test]
fn compute_non_tty_disables_color() {
    let ctx = OutputCtx::compute(false, false, false, false, true);
    assert!(!ctx.color, "non-tty disables color");
    assert!(!ctx.unicode, "non-tty disables unicode");
}

/// no_color=true disables color and unicode.
#[test]
fn compute_no_color_env_disables_color() {
    let ctx = OutputCtx::compute(false, false, true, true, true);
    assert!(!ctx.color, "NO_COLOR disables color");
    assert!(!ctx.unicode, "NO_COLOR disables unicode");
}

/// utf8_locale=false disables color and unicode.
#[test]
fn compute_non_utf8_locale_disables_color() {
    let ctx = OutputCtx::compute(false, false, true, false, false);
    assert!(!ctx.color, "non-utf8 locale disables color");
    assert!(!ctx.unicode, "non-utf8 locale disables unicode");
}

/// NO_COLOR keeps the TUI glyph capability: `tui_unicode` stays true when
/// only `no_color` is hostile, while the CLI gate (`color`/`unicode`) goes
/// off. This is the wiring the TUI reads for its markers, so it pins that
/// `NO_COLOR=1 mind probe` renders monochrome Unicode, not ASCII fallback.
// spec: TUI-65
#[test]
fn compute_no_color_keeps_tui_unicode() {
    let ctx = OutputCtx::compute(false, false, true, true, true);
    assert!(!ctx.color, "NO_COLOR disables color");
    assert!(!ctx.unicode, "NO_COLOR disables the CLI unicode gate");
    assert!(
        ctx.tui_unicode,
        "NO_COLOR must NOT disable the TUI glyph capability (TUI-65)"
    );
}

/// Each genuinely Unicode-hostile signal forces the TUI glyph fallback.
// spec: TUI-65
#[test]
fn compute_tui_unicode_off_for_hostile_modes() {
    // json, ascii, non-tty, non-utf8 locale.
    for (json, ascii, tty, utf8) in [
        (true, false, true, true),
        (false, true, true, true),
        (false, false, false, true),
        (false, false, true, false),
    ] {
        let ctx = OutputCtx::compute(json, ascii, tty, false, utf8);
        assert!(
            !ctx.tui_unicode,
            "tui_unicode must be false (json={json} ascii={ascii} tty={tty} utf8={utf8})"
        );
    }
}

/// color and unicode are always equal (same conjunction). This is the CLI
/// contract (CLI-151 couples them); the TUI's glyph capability is the
/// separate `tui_unicode` field, which deliberately diverges under
/// NO_COLOR (TUI-65).
#[test]
fn compute_color_and_unicode_always_equal() {
    for json in [false, true] {
        for ascii in [false, true] {
            for tty in [false, true] {
                for no_color in [false, true] {
                    for utf8 in [false, true] {
                        let ctx = OutputCtx::compute(json, ascii, tty, no_color, utf8);
                        assert_eq!(
                            ctx.color, ctx.unicode,
                            "color and unicode must be equal \
                                 (json={json} ascii={ascii} tty={tty} no_color={no_color} utf8={utf8})"
                        );
                    }
                }
            }
        }
    }
}

// ==========================================================================
// Glyph selection
// ==========================================================================

#[test]
fn ok_unicode_contains_checkmark_and_ansi() {
    let s = rich().ok();
    assert!(s.contains('✓'), "ok() unicode should contain ✓, got {s:?}");
    assert!(
        s.contains('\x1b'),
        "ok() unicode should contain ANSI code, got {s:?}"
    );
}

#[test]
fn ok_ascii_is_plus_no_ansi() {
    let s = plain().ok();
    assert_eq!(s, "+", "ok() ascii should be '+', got {s:?}");
    assert!(!s.contains('\x1b'), "ok() ascii must not contain ANSI code");
}

#[test]
fn stale_unicode_contains_uparrow_and_ansi() {
    // spec: CLI-155
    let s = rich().stale();
    assert!(
        s.contains('↑'),
        "stale() unicode should contain ↑, got {s:?}"
    );
    assert!(
        s.contains('\x1b'),
        "stale() unicode should contain ANSI code, got {s:?}"
    );
}

#[test]
fn stale_ascii_is_caret_no_ansi() {
    // spec: CLI-155
    let s = plain().stale();
    assert_eq!(s, "^", "stale() ascii should be '^', got {s:?}");
    assert!(
        !s.contains('\x1b'),
        "stale() ascii must not contain ANSI code"
    );
}

#[test]
fn available_unicode_contains_circle_and_ansi() {
    let s = rich().available();
    assert!(
        s.contains('○'),
        "available() unicode should contain ○, got {s:?}"
    );
    assert!(
        s.contains('\x1b'),
        "available() unicode should contain ANSI code"
    );
}

#[test]
fn available_ascii_is_dash_no_ansi() {
    let s = plain().available();
    assert_eq!(s, "-", "available() ascii should be '-', got {s:?}");
    assert!(!s.contains('\x1b'));
}

#[test]
fn warn_unicode_contains_bang_and_ansi() {
    let s = rich().warn();
    assert!(s.contains('!'), "warn() unicode should contain '!'");
    assert!(
        s.contains('\x1b'),
        "warn() unicode should contain ANSI code"
    );
}

#[test]
fn warn_ascii_is_bang_no_ansi() {
    let s = plain().warn();
    assert_eq!(s, "!", "warn() ascii should be '!'");
    assert!(!s.contains('\x1b'));
}

#[test]
fn err_unicode_contains_cross_and_ansi() {
    let s = rich().err();
    assert!(s.contains('✗'), "err() unicode should contain ✗, got {s:?}");
    assert!(s.contains('\x1b'), "err() unicode should contain ANSI code");
}

#[test]
fn err_ascii_is_x_no_ansi() {
    let s = plain().err();
    assert_eq!(s, "x", "err() ascii should be 'x', got {s:?}");
    assert!(!s.contains('\x1b'));
}

#[test]
fn bullet_unicode_is_filled_circle_no_ansi_wrap() {
    let s = rich().bullet();
    assert!(
        s.contains('●'),
        "bullet() unicode should contain ●, got {s:?}"
    );
    // bullet() is not color-wrapped; it has no SGR codes
    assert!(
        !s.contains('\x1b'),
        "bullet() should not contain ANSI codes"
    );
}

#[test]
fn bullet_ascii_is_star_no_ansi() {
    let s = plain().bullet();
    assert_eq!(s, "*", "bullet() ascii should be '*', got {s:?}");
    assert!(!s.contains('\x1b'));
}

// ==========================================================================
// Color wrappers
// ==========================================================================

#[test]
fn color_wrappers_are_noop_when_color_off() {
    let ctx = plain();
    assert_eq!(ctx.green("hi"), "hi");
    assert_eq!(ctx.yellow("hi"), "hi");
    assert_eq!(ctx.red("hi"), "hi");
    assert_eq!(ctx.dim("hi"), "hi");
    assert_eq!(ctx.bold("hi"), "hi");
}

#[test]
fn color_wrappers_wrap_and_reset_when_color_on() {
    let ctx = rich();
    let g = ctx.green("hi");
    assert!(g.starts_with("\x1b[32m"), "green should start with SGR 32");
    assert!(g.ends_with("\x1b[0m"), "green should end with reset");
    assert!(g.contains("hi"), "green should contain the text");

    let y = ctx.yellow("hi");
    assert!(y.starts_with("\x1b[33m"), "yellow should start with SGR 33");
    assert!(y.ends_with("\x1b[0m"));

    let r = ctx.red("hi");
    assert!(r.starts_with("\x1b[31m"), "red should start with SGR 31");
    assert!(r.ends_with("\x1b[0m"));

    let d = ctx.dim("hi");
    assert!(d.starts_with("\x1b[2m"), "dim should start with SGR 2");
    assert!(d.ends_with("\x1b[0m"));

    let b = ctx.bold("hi");
    assert!(b.starts_with("\x1b[1m"), "bold should start with SGR 1");
    assert!(b.ends_with("\x1b[0m"));
}

// ==========================================================================
// visible_width
// ==========================================================================

// wrap_tokens

#[test]
fn wrap_tokens_keeps_a_short_list_on_one_line() {
    let lines = wrap_tokens(&["a,", "b,", "c"], "members: ", "         ", 40);
    assert_eq!(lines, vec!["members: a, b, c"]);
}

#[test]
fn wrap_tokens_breaks_between_tokens_with_a_hanging_indent() {
    let tokens = [
        "skill:review,",
        "rule:style,",
        "agent:planner,",
        "skill:deploy",
    ];
    let lines = wrap_tokens(&tokens, "  m: ", "     ", 30);
    assert_eq!(
        lines,
        vec![
            "  m: skill:review, rule:style,",
            "     agent:planner,",
            "     skill:deploy",
        ]
    );
    assert!(lines.iter().all(|l| visible_width(l) <= 30), "{lines:?}");
}

#[test]
fn wrap_tokens_lets_an_oversized_token_overflow_its_own_line() {
    let long = "x".repeat(50);
    let lines = wrap_tokens(&["a", long.as_str(), "b"], "> ", "  ", 20);
    assert_eq!(
        lines,
        vec!["> a".to_string(), format!("  {long}"), "  b".into()]
    );
}

#[test]
fn wrap_tokens_with_no_tokens_is_the_bare_prefix() {
    let lines = wrap_tokens::<&str>(&[], "members: ", "  ", 40);
    assert_eq!(lines, vec!["members: "]);
}

#[test]
fn visible_width_plain_string_counts_chars() {
    assert_eq!(visible_width("hello"), 5);
    assert_eq!(visible_width(""), 0);
    assert_eq!(visible_width("abc"), 3);
}

#[test]
fn visible_width_colored_equals_plain_width() {
    // A colored "hello" (5 chars) must measure 5, not count the ANSI bytes.
    let colored = "\x1b[32mhello\x1b[0m";
    assert_eq!(
        visible_width(colored),
        5,
        "ANSI codes must not count toward width"
    );
}

#[test]
fn visible_width_multibyte_counts_chars_not_bytes() {
    // "✓" is 3 bytes in UTF-8 but 1 char.
    assert_eq!(visible_width("✓"), 1);
    // "●" is also 3 bytes.
    assert_eq!(visible_width("●"), 1);
    // Combined with ANSI.
    let s = "\x1b[32m✓\x1b[0m";
    assert_eq!(
        visible_width(s),
        1,
        "multi-byte char inside ANSI must count as 1"
    );
}

#[test]
fn visible_width_strips_multiple_escapes() {
    // A string with several SGR codes interspersed.
    let s = "\x1b[1mhello\x1b[0m \x1b[31mworld\x1b[0m";
    // "hello world" = 11 chars (including the space).
    assert_eq!(visible_width(s), 11);
}

#[test]
fn visible_width_counts_wide_cjk_chars_as_two_columns() {
    // A CJK character occupies two terminal columns, not one -- unlike a raw
    // char count (the pre-unicode-width behavior), which would misalign a row
    // containing CJK/emoji against a plain-ASCII row of the same char count.
    assert_eq!(
        visible_width("\u{4e2d}"),
        2,
        "one wide CJK char is 2 columns"
    );
    assert_eq!(
        visible_width("\u{4e2d}\u{6587}"),
        4,
        "two wide CJK chars are 4 columns"
    );
    // Mixed ASCII + wide: 3 narrow (1 each) + 1 wide (2) = 5.
    assert_eq!(visible_width("ab\u{4e2d}c"), 5);
}

// ==========================================================================
// print_rows alignment
// ==========================================================================

/// Collect print_rows output by capturing stdout via a Vec<u8> pipe.
/// Since print_rows uses println! we test alignment logic separately.
///
/// We verify the alignment by inspecting the widths the algorithm would
/// compute for given rows, mirroring the internal logic.
fn compute_column_widths(rows: &[Vec<String>]) -> Vec<usize> {
    let Some(ncols) = rows.iter().map(Vec::len).max() else {
        return vec![];
    };
    let mut widths = vec![0usize; ncols];
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i + 1 < ncols {
                widths[i] = widths[i].max(visible_width(cell));
            }
        }
    }
    widths
}

#[test]
fn print_rows_alignment_plain_cells() {
    let rows = vec![
        vec!["a".to_string(), "bc".to_string(), "desc1".to_string()],
        vec!["xyz".to_string(), "d".to_string(), "desc2".to_string()],
    ];
    let widths = compute_column_widths(&rows);
    // col 0: max("a"=1, "xyz"=3) = 3
    assert_eq!(widths[0], 3, "col 0 width should be 3");
    // col 1: max("bc"=2, "d"=1) = 2
    assert_eq!(widths[1], 2, "col 1 width should be 2");
    // col 2 (last): not padded, so width stays 0
    assert_eq!(widths[2], 0, "last col not padded");
}

#[test]
fn print_rows_colored_cell_aligns_same_as_uncolored() {
    // A colored "+  " should have the same visible width as plain "+" when
    // computing column widths.
    let colored_plus = "\x1b[32m+\x1b[0m".to_string();
    let plain_plus = "+".to_string();

    let rows_colored = vec![
        vec![
            colored_plus.clone(),
            "long-name".to_string(),
            "desc".to_string(),
        ],
        vec!["x".to_string(), "n".to_string(), "desc2".to_string()],
    ];
    let rows_plain = vec![
        vec![
            plain_plus.clone(),
            "long-name".to_string(),
            "desc".to_string(),
        ],
        vec!["x".to_string(), "n".to_string(), "desc2".to_string()],
    ];

    let widths_colored = compute_column_widths(&rows_colored);
    let widths_plain = compute_column_widths(&rows_plain);

    assert_eq!(
        widths_colored[0], widths_plain[0],
        "colored and plain cells in the same column must produce the same width: \
             colored={} plain={}",
        widths_colored[0], widths_plain[0]
    );
}

#[test]
fn print_rows_single_column_no_padding() {
    // A single-column table: the one column is the last column, so no
    // alignment padding is computed.
    let rows = vec![vec!["hello".to_string()], vec!["world!".to_string()]];
    let widths = compute_column_widths(&rows);
    // Only one column, it is the last column, so its width slot stays 0.
    assert_eq!(widths[0], 0);
}

#[test]
fn print_rows_empty_rows_no_panic() {
    let ctx = plain();
    // Must not panic.
    ctx.print_rows(&[]);
    ctx.print_rows(&[vec![]]);
}

// ==========================================================================
// print_rows sanitization (DSC-95 / CLI-232)
// ==========================================================================

/// `print_rows` must sanitize each cell BEFORE composing the line, not
/// after: `strip_ansi_escapes::strip` is a state machine, and an
/// unterminated OSC sequence (`\x1b]` with no terminator) in one cell
/// would consume the rest of an already-composed line -- including a
/// later cell in the same row -- if sanitization ran post-composition.
/// This re-execs the test binary (println! output can't be captured
/// in-process) to prove the later cell survives and the escape is gone.
// spec: CLI-232 DSC-95
#[test]
fn print_rows_sanitizes_each_cell_before_composing_the_line() {
    const ENV: &str = "MIND_TEST_PRINT_ROWS_HOSTILE_CELL";
    const SURVIVOR: &str = "ZZ-PRINT-ROWS-SURVIVOR-ZZ";

    if std::env::var_os(ENV).is_some() {
        // Child role: print one row whose first cell carries an
        // unterminated OSC sequence, and whose second (last) cell is the
        // survivor marker. If sanitization ran on the composed line
        // instead of per-cell, the OSC's runaway consumption would eat
        // the survivor marker too.
        plain().print_rows(&[vec!["evil\x1b]".to_string(), SURVIVOR.to_string()]]);
        std::process::exit(0);
    }

    let exe = std::env::current_exe().expect("path of the running test binary");
    let out = std::process::Command::new(exe)
        .args([
            "--exact",
            "render::tests::print_rows_sanitizes_each_cell_before_composing_the_line",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ENV, "1")
        .output()
        .expect("re-exec the test binary");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !stdout.contains('\x1b'),
        "the escape sequence must not reach the terminal: {stdout:?}"
    );
    assert!(
        stdout.contains(SURVIVOR),
        "the second cell must survive sanitizing the first cell in \
             isolation, not disappear because sanitization ran on the \
             composed line: {stdout:?}"
    );
    assert!(
        stdout.contains("evil"),
        "the non-hostile prefix of the first cell must still be printed \
             (this is not a fail-closed/erase-the-item response): {stdout:?}"
    );
}

/// With color on, a cell keeps the SGR codes mind's own wrappers emit (a
/// green marker, a dimmed column) while every other escape is still
/// stripped, and an unterminated escape cannot consume a kept code after it.
// spec: DSC-95
#[test]
fn print_rows_cells_keep_own_color_and_strip_everything_else() {
    let out = rich();
    let marker = format!("  {}", out.ok());
    assert_eq!(out.sanitize_cell(&marker), marker, "own color must survive");

    let mixed = format!(
        "installed @ {}  {}",
        out.green("abc1234"),
        out.yellow("(outdated)")
    );
    assert_eq!(out.sanitize_cell(&mixed), mixed);

    let hostile = format!("evil\x1b]8;;x\x07name\x1b[8m{}", out.dim("tail"));
    let clean = out.sanitize_cell(&hostile);
    assert!(!clean.contains("\x1b]"), "OSC must be stripped: {clean:?}");
    assert!(
        !clean.contains("\x1b[8m"),
        "conceal must be stripped: {clean:?}"
    );
    assert!(clean.ends_with(&out.dim("tail")), "{clean:?}");

    let dangling = format!("evil\x1b]{}", out.green("kept"));
    assert!(
        out.sanitize_cell(&dangling).ends_with(&out.green("kept")),
        "an unterminated OSC must not eat the code after it"
    );

    // Color off: mind emits no SGR, so every escape is stripped.
    assert_eq!(plain().sanitize_cell("\x1b[32mx\x1b[0m"), "x");
}

// ==========================================================================
// verbose orthogonality (CLI-162)
// ==========================================================================

/// `detect` propagates the `verbose` argument into the context verbatim.
// spec: CLI-162
#[test]
fn detect_propagates_verbose_flag() {
    assert!(
        OutputCtx::detect(false, false, true).verbose,
        "detect(_, _, true) must yield verbose=true"
    );
    assert!(
        !OutputCtx::detect(false, false, false).verbose,
        "detect(_, _, false) must yield verbose=false"
    );
}

/// `verbose` is orthogonal to the color/unicode gate: toggling it does not
/// change color or unicode for otherwise-identical inputs. Whatever the
/// ambient TTY/locale/env resolves to, both contexts must agree on color and
/// unicode; only `verbose` differs.
// spec: CLI-162
#[test]
fn verbose_does_not_affect_color_or_unicode() {
    for json in [false, true] {
        for ascii in [false, true] {
            let off = OutputCtx::detect(json, ascii, false);
            let on = OutputCtx::detect(json, ascii, true);
            assert_eq!(
                off.color, on.color,
                "verbose must not change color (json={json} ascii={ascii})"
            );
            assert_eq!(
                off.unicode, on.unicode,
                "verbose must not change unicode (json={json} ascii={ascii})"
            );
            assert_eq!(
                off.json, on.json,
                "verbose must not change json (json={json} ascii={ascii})"
            );
            assert!(!off.verbose, "verbose=false expected");
            assert!(on.verbose, "verbose=true expected");
        }
    }
}

/// `compute` always leaves `verbose` false (it is set only by `detect`).
// spec: CLI-162
#[test]
fn compute_leaves_verbose_false() {
    for tty in [false, true] {
        for utf8 in [false, true] {
            let ctx = OutputCtx::compute(false, false, tty, false, utf8);
            assert!(
                !ctx.verbose,
                "compute must not set verbose (tty={tty} utf8={utf8})"
            );
        }
    }
}

// ==========================================================================
// Process-global ctx / set_ctx
// ==========================================================================

/// Before set_ctx is ever called (or when the OnceLock has not yet been
/// populated in this process), ctx() returns the plain default.
///
/// Note on set-once semantics: OnceLock is set exactly once per process.
/// Tests share the process, so only the first set_ctx call wins. We keep
/// the default-check test separate from the set-and-read test and accept
/// that only one ordering is observable in a given run; the Rust test
/// harness may run tests in any order. The assertions below are written so
/// they hold regardless of which test runs first:
///   - ctx_default_is_plain checks the plain fallback value, which is the
///     same value that would be returned if set_ctx was never called AND if
///     set_ctx was called with a plain context.
///   - ctx_set_then_get checks that after set_ctx the returned value
///     reflects whatever was set (even if an earlier test already set it,
///     because the harness cannot call set_ctx with a different value once
///     it is already set; we use a plain ctx so both orderings are consistent).
#[test]
fn ctx_default_is_plain() {
    // Whether or not set_ctx has been called, ctx() must never panic and
    // must return a valid OutputCtx.  The plain default has all fields false.
    // If set_ctx was already called with a non-plain value in this process
    // run, this test would observe that value instead — but set_ctx is only
    // called from tests here, and all calls below use the plain context, so
    // the observed value will always have color=false, unicode=false,
    // json=false regardless of ordering.
    let c = ctx();
    assert!(!c.color, "default/plain ctx must have color=false");
    assert!(!c.unicode, "default/plain ctx must have unicode=false");
    assert!(!c.json, "default/plain ctx must have json=false");
}

// ==========================================================================
// CLI-217: note / warn routing
// ==========================================================================

/// Turns a re-exec of this test binary into a one-shot emitter for the
/// routing checks below. Value is `text` or `json`.
const ROUTING_MODE_ENV: &str = "MIND_TEST_RENDER_ROUTING_MODE";
/// Sentinels chosen so they cannot collide with anything libtest itself
/// prints (the test name, `running 1 test`, `ok`).
const NOTE_SENTINEL: &str = "ZZ-RENDER-ROUTING-NOTE-ZZ";
const WARN_SENTINEL: &str = "ZZ-RENDER-ROUTING-WARN-ZZ";
const ROUTING_TEST: &str = "render::tests::note_and_warn_route_by_output_mode";

/// Re-run this binary filtered to the routing test with `mode` installed,
/// and return its (stdout, stderr).
fn routing_probe(mode: &str) -> (String, String) {
    let exe = std::env::current_exe().expect("path of the running test binary");
    let out = std::process::Command::new(exe)
        .args(["--exact", ROUTING_TEST, "--nocapture", "--test-threads=1"])
        .env(ROUTING_MODE_ENV, mode)
        .output()
        .expect("re-exec the test binary");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `note`/`warn` are the single chokepoint CLI-217 rests on, and seven call
/// sites across `install.rs` and `commands/` were converted onto them.
/// Every other test of that conversion is end-to-end through one caller, so
/// none of them pins the helper's own contract; a helper that always wrote
/// to stderr, or that dropped the warn marker, would satisfy all of them
/// (they assert "the note is on stderr under --json", never "and on stdout
/// otherwise, with its marker").
///
/// The routing cannot be observed in-process: `ctx()` is a set-once
/// `OnceLock` shared by every test in this binary, and the helpers write to
/// the real fds rather than returning a string. So this test re-executes
/// the test binary filtered to itself, with the mode in an env var; the
/// child installs that context, emits one `note` and one `warn`, and exits.
// spec: CLI-217
#[test]
fn note_and_warn_route_by_output_mode() {
    if let Ok(mode) = std::env::var(ROUTING_MODE_ENV) {
        // Child role: emit, then exit before libtest prints anything else.
        set_ctx(OutputCtx {
            json: mode == "json",
            color: false,
            unicode: false,
            tui_unicode: false,
            verbose: false,
        });
        note(NOTE_SENTINEL);
        warn(WARN_SENTINEL);
        std::process::exit(0);
    }

    // Text mode: both lines go to stdout, byte for byte the `println!` they
    // replaced, and `warn` carries the context's marker.
    let (text_out, text_err) = routing_probe("text");
    assert!(
        text_out.contains(NOTE_SENTINEL),
        "text mode must write a note to STDOUT (this is the `println!` the \
             conversion replaced): stdout={text_out:?} stderr={text_err:?}"
    );
    assert!(
        !text_err.contains(NOTE_SENTINEL),
        "text mode must not move the note to stderr: {text_err:?}"
    );
    assert!(
        text_out.contains(&format!("! {WARN_SENTINEL}")),
        "warn must prefix the context's warn marker (`!`) and land on \
             stdout in text mode: {text_out:?}"
    );
    assert!(
        !text_err.contains(WARN_SENTINEL),
        "text mode must not move the warning to stderr: {text_err:?}"
    );

    // --json: both lines move to stderr so stdout stays exactly one JSON
    // document. They are ROUTED, not dropped.
    let (json_out, json_err) = routing_probe("json");
    assert!(
        !json_out.contains(NOTE_SENTINEL),
        "under --json a note must never touch stdout: {json_out:?}"
    );
    assert!(
        json_err.contains(NOTE_SENTINEL),
        "under --json the note must still be emitted, on stderr: \
             stdout={json_out:?} stderr={json_err:?}"
    );
    assert!(
        !json_out.contains(WARN_SENTINEL),
        "under --json a warning must never touch stdout: {json_out:?}"
    );
    assert!(
        json_err.contains(&format!("! {WARN_SENTINEL}")),
        "under --json the warning must still be emitted on stderr, marker \
             and all (json forces the capability gate off, so the marker is the \
             ASCII `!`): {json_err:?}"
    );
}

/// set_ctx installs a value that ctx() then returns.
///
/// OnceLock is set-once: only the first set_ctx call in this process wins.
/// We use a plain OutputCtx so the assertion is consistent regardless of
/// whether ctx_default_is_plain ran first.
#[test]
fn ctx_set_then_get_reflects_installed_value() {
    let installed = OutputCtx {
        json: false,
        color: false,
        unicode: false,
        tui_unicode: false,
        verbose: false,
    };
    set_ctx(installed);
    let got = ctx();
    assert_eq!(got.json, installed.json);
    assert_eq!(got.color, installed.color);
    assert_eq!(got.unicode, installed.unicode);
    assert_eq!(got.verbose, installed.verbose);
}
