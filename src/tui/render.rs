//! Ratatui draw functions for the TUI.
//!
//! Pure render of `&App`; no domain-state mutation, no lock (the one exception is
//! the `App::scroll` offset cache, updated here because the viewport height is
//! known only at draw time, TUI-16). The TUI is free to use Unicode (box drawing,
//! geometric markers) for presentation; the ASCII-only rule is for written prose,
//! not the interface.
//!
//! Rendering is responsive (TUI-42): long text wraps to the terminal width and
//! overlays are clamped to the terminal size, so nothing is cut off on a narrow
//! terminal.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap};

use crate::error::Result;
use crate::tui::app::{App, FlatNode};
use crate::tui::tree::TreeNode;

/// The bottom key-hint line. Uses a middot separator and wraps on narrow
/// terminals (TUI-42). Covers navigation (including search and expand/collapse
/// and paging, TUI-64), the mutating actions, and the `?` full keymap overlay.
// spec: TUI-64
const HINTS: &str = " j/k move \u{b7} h/l collapse/expand \u{b7} PgUp/PgDn page \u{b7} / search \u{b7} Enter details \u{b7} Space expand \u{b7} i install \u{b7} d delete \u{b7} s sync \u{b7} u upgrade \u{b7} m meld \u{b7} M unmeld \u{b7} C lobes \u{b7} ? help \u{b7} q quit";

/// [`HINTS`] in the glyphs the terminal shows.
// spec: TUI-65
fn hints(unicode: bool) -> std::borrow::Cow<'static, str> {
    if unicode {
        HINTS.into()
    } else {
        HINTS.replace('\u{b7}', "|").into()
    }
}

/// The keymap the `?` help overlay shows (TUI-64), grouped by category so a user
/// can find a binding without reading `HINTS` (which is necessarily abbreviated
/// to fit the status bar). With its border it fits the 24 rows of a standard
/// terminal.
// spec: TUI-64
const HELP: [(&str, &[(&str, &str)]); 4] = [
    (
        "Navigation",
        &[
            ("j/k, Up/Down", "move"),
            ("h/l, Left/Right", "collapse / expand"),
            ("Space", "collapse or expand"),
            ("PgUp/PgDn", "page up / down (also Ctrl-u / Ctrl-d)"),
            ("Enter", "details and actions; on a dependency, go to it"),
            ("/", "search (Enter keeps it, Esc clears it)"),
        ],
    ),
    (
        "Actions",
        &[
            ("i", "install the item, or all shown under the row"),
            ("d", "uninstall the item, or all of the source"),
            ("s", "sync every source"),
            ("u", "upgrade the out-of-date items"),
            ("m / M", "meld a source / unmeld the selected one"),
            ("C", "agent homes (lobes): a adds one, D removes one"),
        ],
    ),
    (
        "In a confirm",
        &[
            ("y / n", "confirm / cancel"),
            ("f", "confirm an install with --force"),
        ],
    ),
    (
        "General",
        &[
            ("Esc", "cancel, or close what is open"),
            ("Ctrl-u", "empty the text field"),
            ("?", "this help"),
            ("q, Ctrl-C twice", "quit"),
        ],
    ),
];

/// [`HELP`] as lines, its groups apart when there is `room` for that.
fn help_lines(room: usize) -> Vec<Line<'static>> {
    let rows: usize = HELP.iter().map(|(_, keys)| keys.len() + 1).sum();
    let apart = rows + HELP.len() - 1 <= room;
    let mut lines = Vec::new();
    for (i, (group, keys)) in HELP.iter().enumerate() {
        if apart && i > 0 {
            lines.push(Line::default());
        }
        let bold = Style::default().add_modifier(Modifier::BOLD);
        lines.push(Line::styled(*group, bold));
        for (key, does) in *keys {
            lines.push(Line::raw(format!("  {key:<16}{does}")));
        }
    }
    lines
}

/// Estimate how many terminal rows `text` occupies when wrapped at `width`
/// columns (greedy word wrap, hard-splitting words longer than the width).
/// Used to size the hint line and the input modals so wrapped content is never
/// clipped (TUI-42). At least one row.
fn wrapped_rows(text: &str, width: u16) -> u16 {
    let w = width.max(1) as usize;
    let mut rows: u16 = 0;
    for para in text.split('\n') {
        rows = rows.saturating_add(line_rows(para, w));
    }
    rows.max(1)
}

/// Rows one `\n`-free segment needs at `w` columns. An empty segment is one row.
/// Word width is measured with `visible_width` (display columns via
/// `unicode-width`, ANSI-blind), not a raw char count, so a CJK/emoji word does
/// not under-count and wrap later than it actually would on screen (TUI-67).
// spec: TUI-67
fn line_rows(line: &str, w: usize) -> u16 {
    let mut rows: u16 = 1;
    let mut col: usize = 0;
    let place = |word_len: usize, rows: &mut u16, col: &mut usize| {
        // Place a word at the current column, hard-splitting if it is wider than
        // the whole line.
        if word_len <= w {
            *col += word_len;
        } else {
            let extra = (word_len - 1) / w;
            *rows = rows.saturating_add(extra as u16);
            *col = word_len - extra * w;
        }
    };
    for word in line.split(' ') {
        let wl = crate::render::visible_width(word);
        if col == 0 {
            place(wl, &mut rows, &mut col);
        } else if col + 1 + wl <= w {
            col += 1 + wl; // a space then the word
        } else {
            rows = rows.saturating_add(1);
            col = 0;
            place(wl, &mut rows, &mut col);
        }
    }
    rows
}

/// Rows the status/error line gets (TUI-70). Previously clamped to a flat
/// maximum of 3 rows regardless of terminal size, so a long error (a chained
/// `MindError` can run several sentences) was always cut off at 3 lines with
/// no way to read the rest -- the status Paragraph wraps but the layout slot
/// never grew past 3. Instead the cap scales with the terminal height, so a
/// taller terminal shows more of a long message; a fixed reserve (search bar,
/// a minimum tree row, and a minimum hint row) is always held back so a very
/// long message cannot push the tree pane to zero height on a short terminal.
// spec: TUI-70
fn status_height(status_text: &str, width: u16, term_height: u16) -> u16 {
    if status_text.is_empty() {
        return 1;
    }
    const RESERVED: u16 = 3 + 1 + 1; // search bar + min tree row + min hint row
    let cap = term_height.saturating_sub(RESERVED).max(3);
    wrapped_rows(status_text, width).clamp(1, cap)
}

/// Clamp a modal width to the terminal: at least `min` (for readability) but
/// never wider than what is available, so a small terminal does not push the
/// overlay off screen (TUI-42).
fn modal_width(desired: u16, min: u16, avail: u16) -> u16 {
    desired.max(min).min(avail.max(1))
}

/// First-visible-row offset that keeps the `selected` row within the middle
/// two-thirds of a `rows`-high viewport (TUI-16). The offset moves only enough to
/// hold a ~1/6 margin above and below the selection, so the highlight does not
/// reach the top or bottom edge while there are more rows to scroll. `prev` is the
/// previous offset, kept stable while the selection stays inside the band. Near
/// the list ends the highlight may sit at the edge (nothing more to scroll); when
/// everything fits, the offset is 0.
fn scroll_offset(prev: usize, selected: usize, len: usize, rows: usize) -> usize {
    if rows == 0 || len <= rows {
        return 0;
    }
    let max_off = len - rows;
    let margin = rows / 6;
    // The selection must stay within [off + margin, off + rows - 1 - margin].
    let lo = (selected + margin + 1).saturating_sub(rows); // off >= this
    let hi = selected.saturating_sub(margin).min(max_off); // off <= this
    let lo = lo.min(hi); // tiny-viewport safety: never invert the bounds
    prev.clamp(lo, hi)
}

/// Draw the full TUI to the given frame.
pub fn draw(app: &App) -> Result<()> {
    // Get the terminal and draw.
    let mut terminal = crate::tui::term::get_terminal();
    terminal
        .draw(|frame| draw_frame(frame, app))
        .map_err(|e| crate::error::MindError::io("<terminal>", e))?;
    Ok(())
}

fn draw_frame(frame: &mut Frame, app: &App) {
    let size = frame.area();

    // The status line and the hint line grow to as many rows as their text needs
    // at this width (bounded), so neither is truncated on a narrow terminal.
    let status_text = status_text(app);
    let status_h = status_height(&status_text, size.width, size.height);
    let hints = hints(crate::render::ctx().tui_unicode);
    let hint_h = wrapped_rows(&hints, size.width).clamp(1, 3);

    // Layout: search bar at top, main tree in middle, status + hints at bottom.
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),        // search bar
            Constraint::Min(1),           // tree
            Constraint::Length(status_h), // status line(s)
            Constraint::Length(hint_h),   // key hint line(s)
        ])
        .split(size);

    draw_search_bar(frame, app, layout[0]);
    draw_tree(frame, app, layout[1]);
    draw_status(frame, &status_text, app.error.is_some(), layout[2]);
    draw_hints(frame, &hints, layout[3]);

    // If a modal is visible, overlay it.
    if app.modal_visible {
        draw_modal(frame, app, size);
    }

    // If spec-input is active, overlay the spec-input box (TUI-30).
    if app.spec_input_active {
        draw_spec_input(frame, app, size);
    }

    // If the lobes modal is open, overlay it (TUI-23).
    if app.lobes_modal_visible {
        draw_lobes_modal(frame, app, size);
    }

    // If the lobe-path input is active, overlay it (TUI-23).
    if app.lobe_input_active {
        draw_lobe_input(frame, app, size);
    }

    // If the details dialog is open, overlay it (TUI-26).
    if let Some(dialog) = &app.dialog {
        draw_dialog(frame, dialog, size);
    }

    // If namespace-input is active, overlay it (TUI-53). Drawn last so it
    // appears on top of any open dialog (activate_dialog closes the dialog
    // before opening input, so in practice they don't both appear at once).
    // spec: TUI-53
    if app.namespace_input_active {
        draw_namespace_input(frame, app, size);
    }

    // The `?` help overlay is drawn last so it sits on top of everything else
    // (TUI-64); mod.rs's handle_key intercepts every key while it is open so
    // no other overlay is reachable at the same time in practice, but drawing
    // it last keeps the invariant even if that ever changes.
    // spec: TUI-64
    if app.help_visible {
        draw_help(frame, size);
    }
}

/// Draw the `?` keymap help overlay (TUI-64): every key binding grouped by
/// category, centered and clamped to the terminal (TUI-42). Any key closes it
/// (handled in mod.rs's handle_key, not here).
// spec: TUI-64
fn draw_help(frame: &mut Frame, area: Rect) {
    let lines = help_lines(area.height.saturating_sub(2) as usize);
    let w = modal_width(70, 40, area.width);
    let inner_w = w.saturating_sub(2).max(1);
    let rows = lines
        .iter()
        .map(|line| wrapped_rows(&line.to_string(), inner_w));
    let h = rows
        .fold(2, u16::saturating_add)
        .clamp(5.min(area.height.max(1)), area.height.max(1));
    let inner = overlay(frame, area, "Keymap Help (any key closes)", w, h);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

/// A border of ASCII characters, for a terminal that shows no others.
const ASCII_BORDER: ratatui::symbols::border::Set<'static> = ratatui::symbols::border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

/// A bordered block with a title, the common frame for panes and modals.
// spec: TUI-65
fn titled_block(title: &str) -> Block<'_> {
    let block = Block::default().title(title).borders(Borders::ALL);
    if crate::render::ctx().tui_unicode {
        block.border_type(BorderType::Rounded)
    } else {
        block.border_set(ASCII_BORDER)
    }
}

/// The mark before the selected row or an input's text.
// spec: TUI-65
fn pointer(unicode: bool) -> &'static str {
    if unicode { "\u{276f} " } else { "> " }
}

/// Draw `items` in `area`, scrolled so that `selected` shows.
// spec: TUI-91
fn draw_scrolled_list(frame: &mut Frame, items: Vec<ListItem>, selected: usize, area: Rect) {
    let mut state = ListState::default().with_selected(Some(selected));
    frame.render_stateful_widget(List::new(items), area, &mut state);
}

/// Center a `w x h` overlay inside `area` (clamping to fit), render a
/// `Clear` to erase what was under it, render a titled border block -- yellow
/// when color is on, unstyled under NO_COLOR (TUI-65) -- and return the inner
/// `Rect` (the usable content area inside the border). Used by every modal
/// draw function so the centering and Clear logic live in one place (TUI-42).
fn overlay(frame: &mut Frame, area: Rect, title: &str, w: u16, h: u16) -> Rect {
    let w = w.min(area.width.max(1));
    let h = h.min(area.height.max(1));
    let x = (area.width.saturating_sub(w)) / 2;
    let y = (area.height.saturating_sub(h)) / 2;
    let modal_area = Rect::new(x, y, w, h);
    let border_style = if crate::render::ctx().color {
        ratatui::style::Style::default().fg(Color::Yellow)
    } else {
        ratatui::style::Style::default()
    };
    let block = titled_block(title).style(border_style);
    let inner = block.inner(modal_area);
    frame.render_widget(ratatui::widgets::Clear, modal_area);
    frame.render_widget(block, modal_area);
    inner
}

/// The end of `text` that fits in `width` columns, so what is being typed shows.
// spec: TUI-93
fn tail_that_fits(text: &str, width: usize) -> &str {
    text.char_indices()
        .map(|(i, _)| &text[i..])
        .find(|tail| crate::render::visible_width(tail) <= width)
        .unwrap_or_default()
}

fn draw_search_bar(frame: &mut Frame, app: &App, area: Rect) {
    let title = if app.search_focused {
        "Search (ESC to clear)"
    } else {
        "Search (/) to focus"
    };
    // spec: TUI-96
    let filters = crate::tui::tree::filter_flags(app.kind_filter, app.source_filter.as_deref());
    let title = match filters {
        Some(flags) => format!("{title} [{flags}]"),
        None => title.to_string(),
    };
    // spec: TUI-65 - no color under NO_COLOR; BOLD still marks focus.
    let style = if app.search_focused {
        if crate::render::ctx().color {
            Style::default().fg(Color::Yellow)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    } else {
        Style::default()
    };
    let shown = tail_that_fits(&app.search, area.width.saturating_sub(2) as usize);
    let text = Paragraph::new(shown)
        .block(titled_block(&title))
        .style(style);
    frame.render_widget(text, area);
}

fn draw_tree(frame: &mut Frame, app: &App, area: Rect) {
    // spec: TUI-65 - read the process-wide output context once per draw so
    // color/Unicode capability (NO_COLOR, non-UTF-8 locale, --ascii) is honored
    // consistently across every row.
    let rc = crate::render::ctx();
    let items: Vec<ListItem> = app
        .visible
        .iter()
        .map(|node| flat_node_to_list_item(node, rc))
        .collect();

    // Keep the highlighted row within the middle two-thirds of the visible area
    // (TUI-16): compute the first-visible-row offset from the cached previous
    // offset and the real viewport height (area minus the two border rows), then
    // store it back so the scroll position is stable as the selection moves within
    // the band.
    let rows = area.height.saturating_sub(2) as usize;
    let offset = scroll_offset(app.scroll.get(), app.selected, app.visible.len(), rows);
    app.scroll.set(offset);
    // spec: TUI-87
    app.view_rows.set(rows);

    let mut state = ListState::default();
    state.select(Some(app.selected));
    *state.offset_mut() = offset;

    // spec: TUI-65 - selection uses REVERSED (a video attribute, not a color)
    // under NO_COLOR so the highlight stays visible without emitting color, and
    // an ASCII arrow instead of the Unicode highlight symbol under a non-UTF-8
    // locale.
    let highlight_style = if rc.color {
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::REVERSED)
    };

    let list = List::new(items)
        .block(titled_block("Items"))
        .highlight_style(highlight_style)
        .highlight_symbol(pointer(rc.tui_unicode));

    frame.render_stateful_widget(list, area, &mut state);
}

/// Disclosure triangle for an expandable row (Unicode) or its ASCII fallback
/// (TUI-65, M12): a non-UTF-8 locale must not draw a triangle glyph that would
/// come out as mojibake. Two spaces keep non-expandable leaves aligned.
fn expand_marker(expandable: bool, expanded: bool, unicode: bool) -> &'static str {
    if !expandable {
        return "  ";
    }
    match (expanded, unicode) {
        (true, true) => "\u{25be} ",  // down-pointing triangle
        (false, true) => "\u{25b8} ", // right-pointing triangle
        (true, false) => "v ",
        (false, false) => "> ",
    }
}

/// A marker per node kind: filled = present/installed, hollow = available;
/// group headers carry no marker (the bold label leads). ASCII fallback under
/// a non-UTF-8 locale (TUI-65, M12).
fn node_icon(node: &TreeNode, unicode: bool) -> &'static str {
    if unicode {
        match node {
            TreeNode::InstalledGroup | TreeNode::AvailableGroup | TreeNode::UnmanagedGroup => "",
            TreeNode::Source(_) => "\u{25c6} ", // filled diamond
            TreeNode::KindBucket { .. } => "\u{25aa} ", // small square
            TreeNode::InstalledItem(_) => "\u{25cf} ", // filled circle
            TreeNode::AvailableItem(_) => "\u{25cb} ", // hollow circle
            TreeNode::UnmanagedItem(_) => "\u{25cb} ", // hollow circle (not mind-managed)
            TreeNode::SuggestedSource(_) => "\u{25c7} ", // hollow diamond
            // spec: TUI-50 - dependency child nodes under an expanded item.
            TreeNode::DepChild(dep) if dep.is_cycle => "\u{21ba} ", // cycle arrow
            TreeNode::DepChild(_) => "\u{21b3} ",                   // dep arrow
            // spec: TUI-68 - a call-to-action row carries no marker.
            TreeNode::EmptyState => "",
        }
    } else {
        match node {
            TreeNode::InstalledGroup | TreeNode::AvailableGroup | TreeNode::UnmanagedGroup => "",
            TreeNode::Source(_) => "* ",
            TreeNode::KindBucket { .. } => "- ",
            TreeNode::InstalledItem(_) => "+ ",
            TreeNode::AvailableItem(_) => "o ",
            TreeNode::UnmanagedItem(_) => "o ",
            TreeNode::SuggestedSource(_) => "? ",
            TreeNode::DepChild(dep) if dep.is_cycle => "^ ",
            TreeNode::DepChild(_) => "> ",
            TreeNode::EmptyState => "",
        }
    }
}

/// Row style per node kind. Under NO_COLOR (`color == false`) every `fg` is
/// dropped -- only BOLD/DIM survive, since those are video attributes a
/// monochrome terminal still renders, not color (TUI-65, M12).
fn node_style(node: &TreeNode, color: bool) -> Style {
    match node {
        TreeNode::InstalledGroup | TreeNode::AvailableGroup | TreeNode::UnmanagedGroup => {
            Style::default().add_modifier(Modifier::BOLD)
        }
        TreeNode::InstalledItem(_) => {
            if color {
                Style::default().fg(Color::Green)
            } else {
                Style::default()
            }
        }
        TreeNode::AvailableItem(_) => Style::default(),
        TreeNode::UnmanagedItem(_) => {
            if color {
                Style::default().fg(Color::Yellow)
            } else {
                Style::default()
            }
        }
        TreeNode::Source(_) => {
            if color {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default()
            }
        }
        TreeNode::KindBucket { .. } => {
            if color {
                Style::default().fg(Color::Blue)
            } else {
                Style::default()
            }
        }
        TreeNode::SuggestedSource(_) => {
            if color {
                Style::default().fg(Color::Magenta)
            } else {
                Style::default()
            }
        }
        // spec: TUI-50 - dependency children use a dim style to distinguish
        // them from canonical item lines in the same view; DIM survives
        // NO_COLOR (it is a video attribute, not a color).
        TreeNode::DepChild(dep) if dep.is_cycle => {
            let s = Style::default().add_modifier(Modifier::DIM);
            if color { s.fg(Color::DarkGray) } else { s }
        }
        TreeNode::DepChild(_) => {
            if color {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default()
            }
        }
        // spec: TUI-68 - a call-to-action row is dim/secondary, like a hint.
        TreeNode::EmptyState => Style::default().add_modifier(Modifier::DIM),
    }
}

/// A selection/highlight style: colored reverse-video-ish bg+bold when color
/// is on, plain REVERSED (a video attribute, not a color) under NO_COLOR
/// (TUI-65). Shared by the lobes modal list and the details dialog action
/// list, which both highlight the selected row the same way as the main tree.
fn selection_style(color: bool) -> Style {
    if color {
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::REVERSED)
    }
}

/// A dim/secondary text style (hints, disabled-looking rows): DarkGray when
/// color is on, unstyled under NO_COLOR (TUI-65).
fn dim_style(color: bool) -> Style {
    if color {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default()
    }
}

/// The row's label, with the out-of-date marker (TUI-63, mirrors the CLI's
/// CLI-155 `^`/`↑` stale glyph) on an installed item that `upgrade` would act
/// on. It goes before the description, which a narrow terminal cuts off.
// spec: TUI-63
fn label_with_marker(node: &FlatNode, unicode: bool) -> String {
    let TreeNode::InstalledItem(info) = &node.node else {
        return node.label.clone();
    };
    if !info.stale {
        return node.label.clone();
    }
    let marker = if unicode { "\u{2191}" } else { "^" };
    let heading = info.heading();
    let rest = node.label.strip_prefix(&heading).unwrap_or_default();
    format!("{heading} {marker}{rest}")
}

fn flat_node_to_list_item(node: &FlatNode, rc: crate::render::OutputCtx) -> ListItem<'_> {
    let indent = "  ".repeat(node.depth);
    let expand_marker = expand_marker(node.expandable, node.expanded, rc.tui_unicode);
    let icon = node_icon(&node.node, rc.tui_unicode);
    let style = node_style(&node.node, rc.color);

    let label = label_with_marker(node, rc.tui_unicode);
    let text = format!("{indent}{expand_marker}{icon}{label}");
    ListItem::new(Line::from(vec![Span::styled(text, style)]))
}

/// The status-line text for the current app state (error takes precedence).
fn status_text(app: &App) -> String {
    if let Some(err) = &app.error {
        format!("ERROR: {err}")
    } else if let Some(msg) = &app.status {
        msg.clone()
    } else {
        String::new()
    }
}

fn draw_status(frame: &mut Frame, text: &str, is_error: bool, area: Rect) {
    // spec: TUI-65 - status/error text drops color under NO_COLOR; an error
    // still stands out via BOLD (a video attribute, not a color).
    let rc = crate::render::ctx();
    let style = if rc.color {
        let color = if is_error { Color::Red } else { Color::Green };
        Style::default().fg(color)
    } else if is_error {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let widget = Paragraph::new(text.to_string())
        .style(style)
        .wrap(Wrap { trim: false });
    frame.render_widget(widget, area);
}

fn draw_hints(frame: &mut Frame, hints: &str, area: Rect) {
    // spec: TUI-65 - no color under NO_COLOR.
    let style = if crate::render::ctx().color {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default()
    };
    let widget = Paragraph::new(hints)
        .style(style)
        .wrap(Wrap { trim: false });
    frame.render_widget(widget, area);
}

/// Draw the spec-input box (TUI-30): a small centered dialog where the user
/// types a repo spec, optionally followed by `meld` flags (TUI-77).
// spec: TUI-30 TUI-77
fn draw_spec_input(frame: &mut Frame, app: &App, area: Rect) {
    let hint = "Enter a repo spec, optionally followed by meld flags, then press Enter. Esc to cancel.\n\
                Examples: owner/repo  |  /path/to/repo  |  https://github.com/owner/repo  |  git@github.com:owner/repo\n\
                Flags: --pin branch=NAME|tag=NAME|REF  --profile NAME  --no-default-profile  --all-profiles  --namespace PREFIX  --learn GLOB";
    draw_input_modal(
        frame,
        area,
        "Meld: enter repo spec",
        hint,
        &app.spec_input_text,
    );
}

/// Draw the lobes management modal (TUI-23): shows the configured agent homes
/// with navigation and `a`/`D` bindings for add/remove (CLI-111..113). The
/// managed policy's lobes come first, and are the only ones under a lock.
// spec: TUI-23 TUI-90 CLI-111 CLI-112 CLI-113
fn draw_lobes_modal(frame: &mut Frame, app: &App, area: Rect) {
    let rc = crate::render::ctx();
    let w = modal_width(area.width * 2 / 3, 50, area.width);
    let h = ((app.policy_lobes.len() + app.lobes.len()) as u16 + 8)
        .min(area.height.saturating_sub(4).max(1))
        .max(8.min(area.height.max(1)));
    let inner = overlay(frame, area, "Agent Homes (Lobes)", w, h);

    // Build lobe list items.
    let row = |text: String, style| ListItem::new(Line::from(vec![Span::styled(text, style)]));
    let mut items: Vec<ListItem> = app
        .policy_lobes
        .iter()
        .map(|lobe| row(format!("  {lobe}  (managed policy)"), dim_style(rc.color)))
        .collect();
    if app.lobes.is_empty() && !app.lobes_locked {
        let none = "  (none configured - using default)".to_string();
        items.push(row(none, dim_style(rc.color)));
    }
    items.extend(app.lobes.iter().enumerate().map(|(i, lobe)| {
        let style = if i == app.lobes_selected {
            selection_style(rc.color)
        } else if rc.color {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        };
        row(format!("  {lobe}"), style)
    }));

    let hint_line = if app.lobes_locked {
        "  set by the managed policy    [Esc/q] close"
    } else {
        "  [a] add   [D] remove   [Esc/q] close"
    };

    // Split modal area: list at top, hint at bottom.
    let hint_h = 1u16;
    let list_h = inner.height.saturating_sub(hint_h);
    let splits = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(list_h), Constraint::Length(hint_h)])
        .split(inner);

    let selected = app.policy_lobes.len() + app.lobes_selected;
    draw_scrolled_list(frame, items, selected, splits[0]);

    let hint = Paragraph::new(hint_line)
        .style(dim_style(rc.color))
        .wrap(Wrap { trim: false });
    frame.render_widget(hint, splits[1]);
}

/// Draw the details-and-actions dialog opened with Enter on a source or item
/// (TUI-26): the node's detail at the top, its valid actions as a selectable
/// list, and a key hint. Centered and clamped to the terminal (TUI-42).
// spec: TUI-26
fn draw_dialog(frame: &mut Frame, dialog: &crate::tui::app::Dialog, area: Rect) {
    let rc = crate::render::ctx();
    let w = modal_width(area.width * 2 / 3, 40, area.width);
    let text = dialog.detail.join("\n");
    // spec: TUI-91
    let detail_h = wrapped_rows(&text, w.saturating_sub(2));
    let actions_h = (dialog.actions.len() as u16).max(1);
    let content_h = detail_h
        .saturating_add(1)
        .saturating_add(actions_h)
        .saturating_add(1);
    let h = content_h
        .saturating_add(2)
        .clamp(6.min(area.height.max(1)), area.height.max(1));
    let inner = overlay(frame, area, &dialog.title, w, h);
    // On a terminal too short for both, the detail gives way to the actions,
    // down to a third of the dialog.
    let room = inner.height.saturating_sub(2);
    let detail_h = detail_h.min(room.saturating_sub(actions_h).max(room / 3));

    let splits = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(detail_h),
            Constraint::Length(1), // blank separator
            Constraint::Min(1),
            Constraint::Length(1), // hint
        ])
        .split(inner);

    let detail_style = if rc.color {
        Style::default().fg(Color::Gray)
    } else {
        Style::default()
    };
    let detail = Paragraph::new(text)
        .style(detail_style)
        .wrap(Wrap { trim: false });
    frame.render_widget(detail, splits[0]);

    // spec: TUI-65 - the marker glyph respects the TUI glyph capability
    // (tui_unicode, which NO_COLOR does not turn off).
    let marker_glyph = pointer(rc.tui_unicode);
    let items: Vec<ListItem> = dialog
        .actions
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let marker = if i == dialog.selected {
                marker_glyph
            } else {
                "  "
            };
            let style = if i == dialog.selected {
                selection_style(rc.color)
            } else {
                Style::default()
            };
            ListItem::new(Line::from(vec![Span::styled(
                format!("{marker}{}", a.label),
                style,
            )]))
        })
        .collect();
    draw_scrolled_list(frame, items, dialog.selected, splits[2]);

    let keys = if dialog.actions.is_empty() {
        "  [Esc/n] close"
    } else {
        "  [j/k] move   [Enter/y] run   [Esc/n] close"
    };
    let hint = Paragraph::new(keys)
        .style(dim_style(rc.color))
        .wrap(Wrap { trim: false });
    frame.render_widget(hint, splits[3]);
}

/// Draw the lobe-path input box (TUI-23): where the user types the path for a
/// new agent home to add via `config lobes add` (CLI-112).
// spec: TUI-23 CLI-112
fn draw_lobe_input(frame: &mut Frame, app: &App, area: Rect) {
    let hint = "Enter the agent home path (e.g. ~/.other-ai) then press Enter. Esc to cancel.";
    draw_input_modal(
        frame,
        area,
        "Add Agent Home (Lobe)",
        hint,
        &app.lobe_input_text,
    );
}

/// Draw the namespace-input box (TUI-53): where the user types a namespace
/// prefix to install items under `<prefix>:<name>` (NS-1). Empty input clears
/// any consumer alias (falls back to [source].namespace or no prefix). Only
/// reachable when the source has no installed items (NS-30).
// spec: TUI-53 NS-30
fn draw_namespace_input(frame: &mut Frame, app: &App, area: Rect) {
    let hint = "Enter a namespace prefix (e.g. jk) to install items as jk:<name>. Leave empty for no prefix. Enter to save, Esc to cancel.";
    draw_input_modal(
        frame,
        area,
        "Set Namespace",
        hint,
        &app.namespace_input_text,
    );
}

/// A centered single-field input dialog: a wrapped hint, a blank line, and the
/// input line. Width is clamped to the terminal and height grows to fit the
/// wrapped hint, so neither overflows on a narrow terminal (TUI-42).
fn draw_input_modal(frame: &mut Frame, area: Rect, title: &str, hint: &str, input: &str) {
    let w = modal_width(area.width / 2, 50, area.width);
    let inner_w = w.saturating_sub(2).max(1); // minus the side borders
    let input = format!("{}{input}", pointer(crate::render::ctx().tui_unicode));
    let input_h = wrapped_rows(&input, inner_w);
    // hint rows + 1 blank + input rows + 2 borders.
    let content_h = wrapped_rows(hint, inner_w)
        .saturating_add(1)
        .saturating_add(input_h);
    let h = content_h
        .saturating_add(2)
        .clamp(5.min(area.height.max(1)), area.height.max(1));
    let inner = overlay(frame, area, title, w, h);
    // spec: TUI-91 -- on a terminal too short for both, the hint is cut.
    let splits = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(input_h),
        ])
        .split(inner);
    let wrapped = |s: &str| Paragraph::new(s.to_string()).wrap(Wrap { trim: false });
    frame.render_widget(wrapped(hint), splits[0]);
    frame.render_widget(wrapped(&input), splits[2]);
}

/// The confirm modal's text: the prompt, with the dependency tree below it
/// when a Learn carries one (DEP-40).
// spec: DEP-40
fn confirm_modal_text(action: &crate::tui::app::PendingAction) -> String {
    match action.dep_tree.as_deref() {
        Some(tree) => format!("{}\n\n{}", action.description, tree.trim_end_matches('\n')),
        None => action.description.clone(),
    }
}

/// The confirm modal's key hint; an install offers its `--force` confirm.
// spec: TUI-82
fn confirm_modal_hint(action: &crate::tui::app::PendingAction) -> &'static str {
    if action.kind.can_force() {
        "  [y] confirm   [f] confirm with --force   [n/Esc] cancel"
    } else {
        "  [y] confirm   [n/Esc] cancel"
    }
}

fn draw_modal(frame: &mut Frame, app: &App, area: Rect) {
    let Some(action) = &app.pending_action else {
        return;
    };

    let text = confirm_modal_text(action);
    let hint = confirm_modal_hint(action);

    // Center a dialog sized to the content. Width grows to fit the widest line
    // (tree rows can be long), bounded by the terminal; height to the wrapped
    // line count, also bounded. Measured in display columns (TUI-67), not a
    // raw char count, so a CJK/emoji-heavy line still gets a wide-enough modal.
    // spec: TUI-67
    let content_w = text
        .lines()
        .chain([hint])
        .map(crate::render::visible_width)
        .max()
        .unwrap_or(0) as u16;
    let w = content_w
        .saturating_add(4)
        .max(area.width / 2)
        .max(40)
        .min(area.width.max(1));
    let inner_w = w.saturating_sub(2).max(1);
    let text_h = wrapped_rows(&text, inner_w);
    let hint_h = wrapped_rows(hint, inner_w);
    // A blank row between the text and the hint, and the two borders.
    let h = text_h
        .saturating_add(hint_h)
        .saturating_add(3)
        .clamp(5.min(area.height.max(1)), area.height.max(1));
    let inner = overlay(frame, area, "Confirm", w, h);

    // spec: TUI-91 -- the keys stay on screen; the text above them is cut, and
    // says so.
    let splits = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(hint_h),
        ])
        .split(inner);
    let wrapped = |s: String| Paragraph::new(s).wrap(Wrap { trim: false });
    let hidden = text_h.saturating_sub(splits[0].height);
    frame.render_widget(wrapped(text), splits[0]);
    if hidden > 0 {
        let more = format!("  ... {hidden} more line(s) do not fit");
        frame.render_widget(
            Paragraph::new(more).style(dim_style(crate::render::ctx().color)),
            splits[1],
        );
    }
    frame.render_widget(wrapped(hint.to_string()), splits[2]);
}

#[cfg(test)]
mod tests;
