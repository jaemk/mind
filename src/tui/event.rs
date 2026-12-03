//! crossterm input -> Intent mapping for the TUI event loop.
//!
//! Defines the Intent enum (what the user wants to do) and maps crossterm
//! KeyEvents to Intents. Pure: no I/O beyond receiving the event.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What the user intends to do, independent of the actual key binding.
// spec: TUI-11
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // all variants are part of the public TUI event API
pub enum Intent {
    /// Move selection up.
    MoveUp,
    /// Move selection down.
    MoveDown,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// Expand the selected node.
    Expand,
    /// Collapse the selected node (or jump to parent).
    Collapse,
    /// Toggle expand/collapse on the selected node.
    ToggleExpand,
    /// Open the details-and-actions dialog for the focused node (TUI-26).
    OpenDialog,
    /// Jump to the search box.
    JumpToSearch,
    /// Append a character to the search string.
    SearchChar(char),
    /// Delete the last character of the search string.
    SearchBackspace,
    /// Clear the search string.
    SearchClear,
    /// Submit (close) the search box.
    SearchSubmit,
    /// Confirm a pending action.
    ConfirmAction,
    /// Cancel a pending action.
    CancelAction,
    /// Install the selected available item (TUI-20).
    ActionLearn,
    /// Uninstall the selected installed item (TUI-20).
    ActionForget,
    /// Sync all sources (TUI-22).
    ActionSync,
    /// Upgrade pending items (TUI-22).
    ActionUpgrade,
    /// Meld a source (TUI-21).
    ActionMeld,
    /// Unmeld a source (TUI-21).
    ActionUnmeld,
    /// Type a character into the spec-input box (TUI-30).
    SpecInputChar(char),
    /// Delete the last character in the spec-input box (TUI-30).
    SpecInputBackspace,
    /// Submit the spec-input box (TUI-30).
    SpecInputSubmit,
    /// Preview result ready: spec and name from the shallow clone (TUI-30).
    PreviewReady { spec: String, name: String },
    /// Preview failed with the given error message (TUI-30).
    PreviewError { message: String },
    /// Open the lobes management modal (TUI-23, CLI-111).
    // spec: TUI-23
    ActionLobes,
    /// Initiate adding a lobe from within the lobes modal (TUI-23, CLI-112).
    // spec: TUI-23
    ActionLobeAdd,
    /// Initiate removing the selected lobe from within the lobes modal (TUI-23, CLI-113).
    // spec: TUI-23
    ActionLobeRemove,
    /// Type a character into the lobe-path input box (TUI-23).
    // spec: TUI-23
    LobeInputChar(char),
    /// Delete the last character in the lobe-path input box (TUI-23).
    // spec: TUI-23
    LobeInputBackspace,
    /// Submit the lobe-path input box (TUI-23).
    // spec: TUI-23
    LobeInputSubmit,
    /// Move selection up within the lobes modal list.
    LobeSelectUp,
    /// Move selection down within the lobes modal list.
    LobeSelectDown,
    /// Type a character into the namespace-input box (TUI-53).
    // spec: TUI-53
    NamespaceInputChar(char),
    /// Delete the last character in the namespace-input box (TUI-53).
    // spec: TUI-53
    NamespaceInputBackspace,
    /// Quit the TUI.
    Quit,
    /// Toggle the `?` keymap help overlay (TUI-64).
    // spec: TUI-64
    ToggleHelp,
    /// No recognized binding.
    None,
}

/// Map a crossterm KeyEvent to an Intent.
// spec: TUI-11
pub fn key_to_intent(key: KeyEvent) -> Intent {
    match (key.code, key.modifiers) {
        // Navigation
        (KeyCode::Up, _) | (KeyCode::Char('k'), KeyModifiers::NONE) => Intent::MoveUp,
        (KeyCode::Down, _) | (KeyCode::Char('j'), KeyModifiers::NONE) => Intent::MoveDown,
        (KeyCode::PageUp, _) | (KeyCode::Char('u'), KeyModifiers::CONTROL) => Intent::PageUp,
        (KeyCode::PageDown, _) | (KeyCode::Char('d'), KeyModifiers::CONTROL) => Intent::PageDown,
        (KeyCode::Right, _) | (KeyCode::Char('l'), KeyModifiers::NONE) => Intent::Expand,
        (KeyCode::Left, _) | (KeyCode::Char('h'), KeyModifiers::NONE) => Intent::Collapse,
        // Enter opens the details/action dialog (TUI-26); Space toggles expansion,
        // since Enter no longer does on a source or item.
        (KeyCode::Enter, _) => Intent::OpenDialog,
        (KeyCode::Char(' '), KeyModifiers::NONE) => Intent::ToggleExpand,

        // Search
        (KeyCode::Char('/'), KeyModifiers::NONE) => Intent::JumpToSearch,
        (KeyCode::Esc, _) => Intent::SearchClear,
        (KeyCode::Backspace, _) => Intent::SearchBackspace,
        (KeyCode::Tab, _) => Intent::SearchSubmit,

        // Actions
        (KeyCode::Char('i'), KeyModifiers::NONE) => Intent::ActionLearn,
        (KeyCode::Char('d'), KeyModifiers::NONE) => Intent::ActionForget,
        (KeyCode::Char('s'), KeyModifiers::NONE) => Intent::ActionSync,
        (KeyCode::Char('u'), KeyModifiers::NONE) => Intent::ActionUpgrade,
        (KeyCode::Char('m'), KeyModifiers::NONE) => Intent::ActionMeld,
        (KeyCode::Char('M'), KeyModifiers::SHIFT) => Intent::ActionUnmeld,
        // Lobe management: `C` opens the lobes modal (TUI-23).
        // spec: TUI-23
        (KeyCode::Char('C'), KeyModifiers::SHIFT) => Intent::ActionLobes,
        // `?` opens the keymap help overlay (TUI-64). Matched with a wildcard
        // modifier: terminals commonly report '?' with SHIFT set (it is
        // Shift+/ on a US layout), so a modifier-specific match would miss it.
        // spec: TUI-64
        (KeyCode::Char('?'), _) => Intent::ToggleHelp,

        // Confirm / cancel
        (KeyCode::Char('y'), KeyModifiers::NONE) => Intent::ConfirmAction,
        (KeyCode::Char('n'), KeyModifiers::NONE) => Intent::CancelAction,

        // Quit
        (KeyCode::Char('q'), KeyModifiers::NONE) | (KeyCode::Char('Q'), KeyModifiers::SHIFT) => {
            Intent::Quit
        }
        (KeyCode::Char('c'), KeyModifiers::CONTROL) => Intent::Quit,
        // Note: Ctrl+C maps to Quit here, not SearchClear (ESC handles clear).

        // Pass other chars through to search if they are printable
        (KeyCode::Char(c), KeyModifiers::NONE | KeyModifiers::SHIFT) => Intent::SearchChar(c),

        _ => Intent::None,
    }
}

#[cfg(test)]
mod tests;
