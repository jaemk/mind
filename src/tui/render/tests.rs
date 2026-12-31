#![cfg(test)]

use super::*;
use crate::tui::app::{ActionKind, App, PendingAction};
use crate::tui::tree::{InstalledInfo, SourceInfo, TreeNode};
use ratatui::style::Modifier;

fn installed_node(stale: bool) -> TreeNode {
    TreeNode::InstalledItem(InstalledInfo {
        key: "skill:review".to_string(),
        display_key: "skill:review".to_string(),
        name: "review".to_string(),
        source: "local/agents".to_string(),
        kind: crate::kind::ItemKind::Skill,
        commit: "abc12345".to_string(),
        description: None,
        stale,
    })
}

// ==========================================================================
// TUI-65: NO_COLOR / non-UTF-8 locale (M12)
// ==========================================================================

#[test]
fn expand_marker_ascii_fallback_has_no_unicode() {
    // spec: TUI-65 - under a non-UTF-8 locale (unicode=false) the disclosure
    // triangle must not draw a Unicode glyph that would come out as mojibake.
    for expanded in [true, false] {
        let m = expand_marker(true, expanded, false);
        assert!(
            m.is_ascii(),
            "ASCII-mode expand marker must be pure ASCII: {m:?}"
        );
    }
    // Non-expandable stays the same two-space filler in both modes.
    assert_eq!(expand_marker(false, false, true), "  ");
    assert_eq!(expand_marker(false, false, false), "  ");
}

#[test]
fn expand_marker_unicode_mode_uses_triangles() {
    // spec: TUI-65
    assert_eq!(expand_marker(true, true, true), "\u{25be} ");
    assert_eq!(expand_marker(true, false, true), "\u{25b8} ");
}

#[test]
fn node_icon_ascii_fallback_has_no_unicode() {
    // spec: TUI-65 - every node kind's ASCII icon must be pure ASCII.
    let node = installed_node(false);
    let icon = node_icon(&node, false);
    assert!(
        icon.is_ascii(),
        "ASCII-mode icon must be pure ASCII: {icon:?}"
    );
    assert_eq!(icon, "+ ");
}

#[test]
fn node_icon_unicode_mode_uses_geometric_marker() {
    // spec: TUI-65
    let node = installed_node(false);
    assert_eq!(node_icon(&node, true), "\u{25cf} ");
}

#[test]
fn node_style_drops_fg_color_under_no_color() {
    // spec: TUI-65 - NO_COLOR (color=false) must not set any `fg`; ratatui's
    // `Style::default()` has `fg: None`, so this is directly observable.
    let installed = installed_node(false);
    let src = TreeNode::Source(SourceInfo {
        name: "local/agents".to_string(),
    });
    assert_eq!(
        node_style(&installed, false).fg,
        None,
        "installed item must carry no fg color under NO_COLOR"
    );
    assert_eq!(
        node_style(&src, false).fg,
        None,
        "source node must carry no fg color under NO_COLOR"
    );
    // With color on, the installed row IS colored (green), proving the
    // false-branch above is a real gate and not just an always-None style.
    assert!(
        node_style(&installed, true).fg.is_some(),
        "installed item must carry a fg color when color is on"
    );
}

#[test]
fn status_height_empty_text_is_one_row() {
    // spec: TUI-70
    assert_eq!(status_height("", 80, 40), 1);
}

#[test]
fn status_height_grows_past_three_rows_on_a_tall_terminal() {
    // spec: TUI-70 - a long error must be able to claim more than the old
    // flat 3-row ceiling when the terminal is tall enough to show it; a
    // regression to the old `clamp(1, 3)` would cap this at 3 regardless
    // of the 40-row terminal.
    let long_error = "ERROR: ".to_string() + &"word ".repeat(60); // wraps to many rows at width 20
    let h = status_height(&long_error, 20, 40);
    assert!(
        h > 3,
        "a long error on a tall terminal must get more than 3 rows, got {h}"
    );
}

#[test]
fn status_height_never_starves_the_tree_pane_on_a_short_terminal() {
    // spec: TUI-70 - even an extremely long message must leave the fixed
    // reserve (search bar + minimum tree + minimum hint row) on a short
    // terminal, so the status pane cannot claim the whole screen.
    let long_error = "x ".repeat(500);
    let h = status_height(&long_error, 10, 12);
    assert!(
        h <= 12,
        "status height must never exceed the terminal height: {h}"
    );
    assert!(
        h < 12 - 3,
        "some rows must remain for search/tree/hints on a 12-row terminal: {h}"
    );
}

#[test]
fn selection_style_uses_reversed_not_bg_color_under_no_color() {
    // spec: TUI-65 - the selection highlight must not set a `bg` color under
    // NO_COLOR, and must instead use the REVERSED modifier so the row is
    // still visually distinguishable on a monochrome terminal.
    let mono = selection_style(false);
    assert_eq!(mono.bg, None, "no bg color under NO_COLOR: {mono:?}");
    assert!(
        mono.add_modifier.contains(Modifier::REVERSED),
        "must use REVERSED under NO_COLOR: {mono:?}"
    );
    let colored = selection_style(true);
    assert!(colored.bg.is_some(), "color mode sets a bg: {colored:?}");
}

#[test]
fn dim_style_drops_fg_under_no_color() {
    // spec: TUI-65
    assert_eq!(dim_style(false).fg, None);
    assert!(dim_style(true).fg.is_some());
}

#[test]
fn the_out_of_date_marker_comes_before_the_description() {
    // spec: TUI-63 TUI-65 - where a narrow terminal does not cut it off; its
    // glyph respects the unicode capability. A current row has none.
    let row = |stale: bool, description: &str| {
        let node = installed_node(stale);
        let TreeNode::InstalledItem(info) = &node else {
            unreachable!()
        };
        let label = format!("{}{description}", info.heading());
        FlatNode {
            id: "i".to_string(),
            label,
            depth: 3,
            expandable: false,
            expanded: false,
            node,
        }
    };
    let heading = row(false, "").label;
    let described = " - Reviews code";
    let marked = |glyph: &str| format!("{heading} {glyph}{described}");
    assert_eq!(
        label_with_marker(&row(true, described), true),
        marked("\u{2191}")
    );
    assert_eq!(label_with_marker(&row(true, described), false), marked("^"));
    assert_eq!(
        label_with_marker(&row(true, ""), false),
        format!("{heading} ^")
    );
    let current = row(false, described);
    assert_eq!(label_with_marker(&current, true), current.label);
}

#[test]
fn hints_line_covers_search_collapse_paging_and_help() {
    // spec: TUI-64 - M11 discoverability: the bottom hint line must mention
    // search, h/l collapse/expand, paging, and the `?` help key, not just the
    // subset that existed before (which omitted all four).
    assert!(
        HINTS.contains("/ search"),
        "HINTS must mention search: {HINTS:?}"
    );
    assert!(
        HINTS.contains("h/l"),
        "HINTS must mention h/l collapse/expand: {HINTS:?}"
    );
    assert!(
        HINTS.to_lowercase().contains("page"),
        "HINTS must mention paging: {HINTS:?}"
    );
    assert!(
        HINTS.contains("? help"),
        "HINTS must mention the ? help key: {HINTS:?}"
    );
}

#[test]
fn the_help_shows_every_key_on_a_standard_terminal() {
    // spec: TUI-64 - whole on 80x24, with the groups apart on a taller one.
    for h in [24, 40] {
        let shown = drawn(80, h, |f| draw_help(f, f.area()));
        for (group, keys) in HELP {
            assert!(shown.contains(group), "{group:?}: {shown}");
            for (key, does) in keys {
                let line = format!("  {key:<16}{does}");
                assert!(shown.contains(&line), "{line:?}: {shown}");
            }
        }
    }
    let rows: usize = HELP.iter().map(|(_, keys)| keys.len() + 1).sum();
    assert_eq!(help_lines(rows).len(), rows);
    assert_eq!(help_lines(38).len(), rows + HELP.len() - 1);
}

#[test]
fn the_help_names_every_key_of_the_hint_line() {
    // spec: TUI-64
    let keys: Vec<&str> = HELP
        .iter()
        .flat_map(|(_, keys)| keys.iter().flat_map(|(k, _)| k.split([' ', ','])))
        .collect();
    for hint in HINTS.split('\u{b7}') {
        let key = hint.split_whitespace().next().unwrap();
        assert!(keys.contains(&key), "{key:?} is not in {keys:?}");
    }
}

#[test]
fn the_search_bar_names_the_filters_in_effect() {
    // spec: TUI-96
    let kind = Some(crate::kind::ItemKind::Skill);
    let bar = |app: &App| drawn(80, 3, |f| draw_search_bar(f, app, f.area()));
    let plain = bar(&App::new(String::new(), None, None));
    assert!(plain.contains("Search (/) to focus"), "{plain}");
    assert!(!plain.contains('['), "{plain}");

    let mut app = App::new("lint".to_string(), kind, Some("me/*".to_string()));
    let both = bar(&app);
    assert!(
        both.contains("Search (/) to focus [--kind skill --source me/*]"),
        "{both}"
    );
    assert!(both.contains("lint"), "{both}");
    app.search_focused = true;
    let focused = bar(&app);
    assert!(
        focused.contains("Search (ESC to clear) [--kind skill"),
        "{focused}"
    );
}

#[test]
fn a_long_search_shows_its_end() {
    // spec: TUI-93
    let app = App::new(format!("{}the end", "x".repeat(100)), None, None);
    let shown = drawn(40, 3, |f| draw_search_bar(f, &app, f.area()));
    assert!(shown.contains("xthe end"), "{shown}");
    assert_eq!(tail_that_fits("abc", 3), "abc");
    assert_eq!(tail_that_fits("abc", 2), "bc");
    // A wide character does not show in half.
    assert_eq!(tail_that_fits("a\u{4e2d}\u{6587}", 3), "\u{6587}");
    assert_eq!(tail_that_fits("\u{4e2d}", 1), "");
}

#[test]
fn an_input_box_on_a_short_terminal_shows_the_input() {
    // spec: TUI-91 - the explanation is cut, not what is being typed.
    let mut app = App::new(String::new(), None, None);
    app.spec_input_text = "owner/repo --pin v1".to_string();
    for h in [6, 10, 40] {
        let shown = drawn(60, h, |f| draw_spec_input(f, &app, f.area()));
        assert!(shown.contains("> owner/repo --pin v1"), "{h}: {shown}");
    }
}

#[test]
fn scroll_offset_keeps_selection_in_middle_band() {
    // spec: TUI-16 - the highlight stays within the middle two-thirds: with a
    // 12-row viewport the margin is 12/6 = 2, so the selection is held between
    // row 2 and row 9 of the band.
    let rows = 12;
    let len = 100;
    // Everything fits -> no scrolling.
    assert_eq!(scroll_offset(0, 5, 8, 12), 0, "list shorter than viewport");
    // At the very top the selection sits at the edge (nothing above to show).
    assert_eq!(scroll_offset(0, 0, len, rows), 0);
    // Moving down within the top band does not scroll yet (selection < rows-1-margin = 9).
    assert_eq!(scroll_offset(0, 9, len, rows), 0, "still inside the band");
    // One past the bottom margin: the view scrolls so the selection stays in the band.
    let off = scroll_offset(0, 10, len, rows);
    assert!(
        off >= 1,
        "must scroll once selection passes the bottom margin: {off}"
    );
    assert!(
        (off..off + rows).contains(&10),
        "selection stays visible after scroll"
    );
    let margin = rows / 6;
    assert!(
        10 >= off + margin && 10 <= off + rows - 1 - margin,
        "selection stays within the middle band [{}, {}], off={off}",
        off + margin,
        off + rows - 1 - margin
    );
}

#[test]
fn scroll_offset_clamps_at_list_end() {
    // spec: TUI-16 - near the end there is nothing further to scroll, so the
    // offset clamps to len-rows and the highlight may reach the bottom edge.
    let rows = 10;
    let len = 30;
    let off = scroll_offset(0, len - 1, len, rows);
    assert_eq!(off, len - rows, "offset clamps to the last full page");
    // The last row is selectable and visible.
    assert!((off..off + rows).contains(&(len - 1)));
}

#[test]
fn scroll_offset_zero_rows_returns_zero_without_panic() {
    // spec: TUI-16 - a zero-height viewport (rows == 0) must not panic on the
    // `len - rows` / margin arithmetic. The `len <= rows` short-circuit does
    // NOT cover this when len > 0 (0 < len is false-leaning), so the explicit
    // `rows == 0` guard is exercised here: it returns 0.
    assert_eq!(scroll_offset(0, 0, 0, 0), 0, "empty list, zero rows");
    assert_eq!(scroll_offset(5, 50, 100, 0), 0, "nonempty list, zero rows");
}

#[test]
fn scroll_offset_tiny_viewport_margin_zero_never_inverts_bounds() {
    // spec: TUI-16 - on a viewport smaller than 6 rows the margin (rows/6) is 0,
    // so the band collapses to the full viewport. The offset must still keep the
    // selection visible and clamp into [0, len-rows] without the lo/hi bounds
    // inverting (the `lo.min(hi)` safety). Regression target: a panic or an
    // off-screen selection on a very short terminal.
    let len = 20;
    for rows in 1..=5usize {
        let margin = rows / 6;
        assert_eq!(margin, 0, "margin is 0 below 6 rows");
        for selected in 0..len {
            let off = scroll_offset(0, selected, len, rows);
            assert!(off <= len - rows, "offset within page range, rows={rows}");
            assert!(
                (off..off + rows).contains(&selected),
                "selection {selected} must stay visible on a {rows}-row viewport, off={off}"
            );
        }
    }
}

#[test]
fn scroll_offset_scrolls_up_when_selection_rises_above_the_band() {
    // spec: TUI-16 - the symmetric case to the scroll-down test: starting from a
    // scrolled-down offset, moving the selection up past the TOP margin must
    // scroll the view up so the highlight does not sit at the very top edge while
    // there are rows above to show. The existing tests only cover downward
    // motion; this pins the upper-bound branch (lo) of the clamp.
    let rows = 12;
    let len = 100;
    let margin = rows / 6; // 2
    // Start scrolled down with the selection near the bottom of the band.
    let prev = 50;
    // Selection moves up to just above the top margin of that band.
    let selected = prev + margin - 1; // 51, inside [prev+margin=52? no] -> above top margin
    let off = scroll_offset(prev, selected, len, rows);
    assert!(off < prev, "view must scroll up: off={off} prev={prev}");
    assert!(
        selected >= off + margin && selected <= off + rows - 1 - margin,
        "selection stays within the middle band [{}, {}] after scrolling up, off={off}",
        off + margin,
        off + rows - 1 - margin
    );
}

#[test]
fn scroll_offset_is_stable_within_the_band() {
    // spec: TUI-16 - a previous offset is preserved while the selection stays
    // inside the band (the list does not jump on every keystroke).
    let rows = 12;
    let len = 100;
    // Selection at row 40 with a prior offset of 35: 40 is within [37, 44], so
    // the offset is left unchanged.
    assert_eq!(scroll_offset(35, 40, len, rows), 35);
}

#[test]
fn wrapped_rows_counts_word_wrap_and_hard_splits() {
    // spec: TUI-42 - the row estimate that keeps wrapped content from being
    // clipped on a narrow terminal.
    // Short text fits on one row.
    assert_eq!(wrapped_rows("hello world", 40), 1);
    // "hello world" (11 cols) at width 7 wraps to "hello" + "world" = 2 rows.
    assert_eq!(wrapped_rows("hello world", 7), 2);
    // Explicit newlines always break (and an empty segment is its own row).
    assert_eq!(wrapped_rows("a\n\nb", 40), 3);
    // A single word longer than the width hard-splits across rows.
    assert_eq!(wrapped_rows("abcdefghij", 4), 3); // 10 cols / 4 -> 3 rows
    // Degenerate width never panics and is at least one row.
    assert!(wrapped_rows("anything", 0) >= 1);
    assert_eq!(wrapped_rows("", 10), 1);
}

#[test]
fn wrapped_rows_measures_wide_chars_by_display_width_not_char_count() {
    // spec: TUI-67 - four CJK chars occupy 8 display columns (2 each), not 4;
    // at a width of 4 a char-count-based estimate would (wrongly) fit them
    // on one row, while a display-width-aware one correctly wraps to 2.
    let cjk = "\u{4e2d}\u{6587}\u{5b57}\u{7b26}"; // 4 chars, 8 columns
    assert_eq!(
        wrapped_rows(cjk, 4),
        2,
        "4 wide chars (8 columns) at width 4 must wrap to 2 rows"
    );
    // The equivalent 8-column-wide ASCII string wraps the same way, proving
    // the two are measured on a common (display-width) basis.
    assert_eq!(wrapped_rows("abcdefgh", 4), 2);
}

#[test]
fn modal_width_clamps_to_the_terminal() {
    // spec: TUI-42 - a modal is at least `min` wide for readability but never
    // wider than the terminal, so it cannot be pushed off screen.
    // Roomy terminal: the minimum floor applies.
    assert_eq!(modal_width(40, 50, 80), 50);
    // Desired above the floor is kept (still within the terminal).
    assert_eq!(modal_width(60, 50, 80), 60);
    // Narrow terminal: clamp below the floor to what is available.
    assert_eq!(modal_width(40, 50, 45), 45);
    assert_eq!(modal_width(40, 50, 10), 10);
}

/// What `draw` puts on a `w` x `h` terminal, one string per row.
fn drawn(w: u16, h: u16, draw: impl Fn(&mut Frame)) -> String {
    let backend = ratatui::backend::TestBackend::new(w, h);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|frame| draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = (0..h)
        .map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect())
        .collect();
    rows.join("\n")
}

/// The lobes window as drawn on a 100x30 terminal.
fn lobes_window(app: &App) -> String {
    drawn(100, 30, |f| draw_lobes_modal(f, app, f.area()))
}

#[test]
fn a_confirm_too_long_for_the_terminal_keeps_its_keys() {
    // spec: TUI-91
    let mut app = App::new(String::new(), None, None);
    let items: Vec<String> = (1..=40).map(|i| format!("skill:s{i} (src)")).collect();
    app.pending_action = Some(PendingAction::new(
        ActionKind::Upgrade,
        format!("Upgrade 40 pending item(s)?\n\n{}", items.join("\n")),
    ));
    let long = drawn(80, 20, |f| draw_modal(f, &app, f.area()));
    // 18 rows inside the border: 16 of text, the note, and the keys.
    assert!(long.contains("skill:s14 (src)"), "{long}");
    assert!(!long.contains("skill:s15 (src)"), "{long}");
    assert!(long.contains("... 26 more line(s) do not fit"), "{long}");
    assert!(long.contains("[y] confirm   [n/Esc] cancel"), "{long}");

    let all = drawn(80, 50, |f| draw_modal(f, &app, f.area()));
    assert!(all.contains("skill:s40 (src)"), "{all}");
    assert!(!all.contains("do not fit"), "{all}");
}

#[test]
fn the_details_dialog_wraps_a_long_description() {
    // spec: TUI-42 TUI-91
    let words: Vec<String> = (1..=30).map(|i| format!("word{i}")).collect();
    let action = |label: String| crate::tui::app::DialogAction {
        label,
        kind: ActionKind::Sync,
        description: String::new(),
    };
    let mut dialog = crate::tui::app::Dialog {
        title: "review".to_string(),
        detail: vec!["kind:   skill".to_string(), String::new(), words.join(" ")],
        actions: vec![action("Install".to_string())],
        selected: 0,
    };
    let shown = drawn(80, 24, |f| draw_dialog(f, &dialog, f.area()));
    assert!(shown.contains("word30"), "{shown}");
    assert!(shown.contains("Install"), "{shown}");

    // More actions than rows: the highlighted one is scrolled into view.
    dialog.actions = (1..=30).map(|i| action(format!("Action {i}."))).collect();
    dialog.selected = 29;
    let shown = drawn(80, 24, |f| draw_dialog(f, &dialog, f.area()));
    assert!(shown.contains("Action 30."), "{shown}");
    assert!(shown.contains("kind:   skill"), "{shown}");
    assert!(shown.contains("[Enter/y] run"), "{shown}");

    // With nothing to run, only the key that closes the dialog is shown.
    dialog.actions.clear();
    let shown = drawn(80, 24, |f| draw_dialog(f, &dialog, f.area()));
    assert!(!shown.contains("run"), "{shown}");
    assert!(shown.contains("[Esc/n] close"), "{shown}");
}

#[test]
fn the_lobes_window_scrolls_to_the_selected_lobe() {
    // spec: TUI-91
    let mut app = App::new(String::new(), None, None);
    app.lobes = (1..=60).map(|i| format!("/lobe/{i}.")).collect();
    assert!(lobes_window(&app).contains("/lobe/1."));
    app.lobes_selected = 59;
    let end = lobes_window(&app);
    assert!(end.contains("/lobe/60."), "{end}");
    assert!(end.contains("[a] add"), "{end}");
    // The keys fit a narrow terminal too.
    let narrow = drawn(60, 20, |f| draw_lobes_modal(f, &app, f.area()));
    assert!(narrow.contains("[Esc/q] close"), "{narrow}");
}

#[test]
fn a_terminal_without_unicode_is_drawn_in_ascii() {
    // spec: TUI-65 - borders, input marks, and hints included. The test context
    // has no Unicode.
    let mut app = App::new(String::new(), None, None);
    app.spec_input_active = true;
    app.spec_input_text = "owner/repo".to_string();
    let shown = drawn(100, 30, |f| draw_frame(f, &app));
    assert!(shown.contains("> owner/repo"), "{shown}");
    assert!(shown.is_ascii(), "{shown}");
    assert!(hints(true).contains('\u{b7}'));
}

#[test]
fn the_lobes_window_shows_the_policys_lobes() {
    // spec: TUI-90
    let mut app = App::new(String::new(), None, None);
    let none = "(none configured - using default)";
    let plain = lobes_window(&app);
    assert!(plain.contains(none), "{plain}");
    assert!(!plain.contains("managed policy"), "{plain}");

    app.policy_lobes = vec!["/opt/corp/claude".to_string()];
    let added = lobes_window(&app);
    assert!(
        added.contains("/opt/corp/claude  (managed policy)"),
        "{added}"
    );
    assert!(added.contains(none), "{added}");
    assert!(added.contains("[a] add"), "{added}");

    app.lobes_locked = true;
    let locked = lobes_window(&app);
    assert!(
        locked.contains("/opt/corp/claude  (managed policy)"),
        "{locked}"
    );
    assert!(!locked.contains(none), "{locked}");
    assert!(!locked.contains("[a] add"), "{locked}");
    assert!(
        locked.contains("set by the managed policy    [Esc/q] close"),
        "{locked}"
    );
}

#[test]
fn confirm_modal_includes_dependency_tree_for_learn() {
    // spec: DEP-40 - a Learn confirm carrying a dependency tree must render
    // that tree in the modal body (so the user sees the closure before
    // applying). A regression that drops the tree from the confirm fails here
    // without needing a TTY.
    let tree = "review (selected)\n  dev (dependency)\n    test (already installed)";
    let mut action = PendingAction::new(
        ActionKind::Learn {
            item_key: "skill:review".to_string(),
            source: "local/agents".to_string(),
        },
        "Install skill:review from local/agents?".to_string(),
    );
    action.dep_tree = Some(tree.to_string());

    let body = confirm_modal_text(&action);
    // Each tree line must appear verbatim in the modal body.
    for line in tree.lines() {
        assert!(
            body.contains(line),
            "confirm modal must show the dependency tree line {line:?}; body was:\n{body}"
        );
    }
    assert!(
        body.contains("Install skill:review from local/agents?"),
        "modal must keep the action description"
    );
}

#[test]
fn confirm_modal_places_tree_after_the_prompt() {
    // spec: DEP-40 - the tree comes after the prompt line, whole and in order.
    let tree = "- skill:review [selected]\n  - agent:dev [dep]\n    - skill:build [installed]";
    let mut action = PendingAction::new(
        ActionKind::Learn {
            item_key: "skill:review".to_string(),
            source: "local/agents".to_string(),
        },
        "Install skill:review from local/agents?".to_string(),
    );
    action.dep_tree = Some(tree.to_string());

    let body = confirm_modal_text(&action);
    let lines: Vec<&str> = body.lines().collect();

    // Prompt is the first line.
    assert_eq!(
        lines.first().copied(),
        Some("Install skill:review from local/agents?"),
        "the prompt must be the first line of the modal body: {body:?}"
    );

    let prompt_idx = 0usize;
    let tree_first_idx = lines
        .iter()
        .position(|l| l.contains("skill:review [selected]"))
        .expect("tree root line must be present");
    let tree_last_idx = lines
        .iter()
        .position(|l| l.contains("skill:build [installed]"))
        .expect("tree leaf line must be present");

    assert!(
        prompt_idx < tree_first_idx,
        "the tree must come AFTER the prompt line: {body:?}"
    );
    // The tree lines are contiguous and in source order.
    assert!(
        tree_first_idx < tree_last_idx,
        "tree lines must keep their source order (root before leaf): {body:?}"
    );

    // This pins that NO tree line was dropped or truncated.
    assert_eq!(
        lines.len(),
        5,
        "prompt + blank + 3 tree lines = 5 lines; got {}: {body:?}",
        lines.len()
    );
    // And every one of the three tree rows survived verbatim.
    for row in tree.lines() {
        assert!(
            lines.contains(&row),
            "tree row {row:?} must appear verbatim (no truncation): {body:?}"
        );
    }
}

#[test]
fn confirm_modal_omits_tree_when_no_dependencies() {
    // spec: DEP-40 - when no dependency tree is attached (closure adds
    // nothing, or a non-Learn action), the confirm stays a plain prompt: no
    // stray tree, just the description.
    let action = PendingAction::new(ActionKind::Sync, "Sync all sources?".to_string());
    let body = confirm_modal_text(&action);
    assert_eq!(
        body, "Sync all sources?",
        "a treeless confirm must be exactly the prompt"
    );
}

#[test]
fn confirm_modal_offers_force_only_for_an_install() {
    // spec: TUI-82 - an install's confirm names the `f` key; a forced
    // retry or a non-install does not.
    let learn = ActionKind::Learn {
        item_key: "skill:b".to_string(),
        source: "s".to_string(),
    };
    let body = confirm_modal_hint(&PendingAction::new(learn.clone(), "Install?".to_string()));
    assert!(body.contains("[f] confirm with --force"), "{body}");
    for kind in [ActionKind::Forced(Box::new(learn)), ActionKind::Sync] {
        let body = confirm_modal_hint(&PendingAction::new(kind, "x".to_string()));
        assert!(!body.contains("[f]"), "{body}");
    }
}
