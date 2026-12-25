#![cfg(test)]

use super::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn key_mod(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

#[test]
fn up_arrow_maps_to_move_up() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Up)), Intent::MoveUp);
}

#[test]
fn k_maps_to_move_up() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Char('k'))), Intent::MoveUp);
}

#[test]
fn down_arrow_maps_to_move_down() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Down)), Intent::MoveDown);
}

#[test]
fn j_maps_to_move_down() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Char('j'))), Intent::MoveDown);
}

#[test]
fn right_arrow_maps_to_expand() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Right)), Intent::Expand);
}

#[test]
fn left_arrow_maps_to_collapse() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Left)), Intent::Collapse);
}

#[test]
fn page_up_maps_to_page_up() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::PageUp)), Intent::PageUp);
}

#[test]
fn page_down_maps_to_page_down() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::PageDown)), Intent::PageDown);
}

#[test]
fn enter_maps_to_open_dialog() {
    // spec: TUI-26 - Enter opens the details/action dialog (not expand-toggle).
    assert_eq!(key_to_intent(key(KeyCode::Enter)), Intent::OpenDialog);
}

#[test]
fn enter_with_any_modifier_still_opens_dialog() {
    // spec: TUI-26 - Enter maps with a wildcard modifier, so a modified Enter
    // (e.g. Shift+Enter from some terminals) still opens the dialog rather than
    // falling through to the printable-char/search arm.
    assert_eq!(
        key_to_intent(key_mod(KeyCode::Enter, KeyModifiers::SHIFT)),
        Intent::OpenDialog
    );
    assert_eq!(
        key_to_intent(key_mod(KeyCode::Enter, KeyModifiers::CONTROL)),
        Intent::OpenDialog
    );
}

#[test]
fn space_maps_to_toggle_expand() {
    // spec: TUI-11 - Space toggles expansion now that Enter opens the dialog.
    assert_eq!(key_to_intent(key(KeyCode::Char(' '))), Intent::ToggleExpand);
}

#[test]
fn slash_maps_to_jump_to_search() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Char('/'))), Intent::JumpToSearch);
}

#[test]
fn esc_maps_to_search_clear() {
    // spec: TUI-11
    assert_eq!(key_to_intent(key(KeyCode::Esc)), Intent::SearchClear);
}

#[test]
fn backspace_maps_to_search_backspace() {
    // spec: TUI-11
    assert_eq!(
        key_to_intent(key(KeyCode::Backspace)),
        Intent::SearchBackspace
    );
}

#[test]
fn q_maps_to_quit() {
    // spec: TUI-41
    assert_eq!(key_to_intent(key(KeyCode::Char('q'))), Intent::Quit);
}

#[test]
fn ctrl_c_maps_to_quit() {
    // spec: TUI-41
    assert_eq!(
        key_to_intent(key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Intent::Quit
    );
}

#[test]
fn i_maps_to_learn() {
    // spec: TUI-20
    assert_eq!(key_to_intent(key(KeyCode::Char('i'))), Intent::ActionLearn);
}

#[test]
fn d_maps_to_forget() {
    // spec: TUI-20
    assert_eq!(key_to_intent(key(KeyCode::Char('d'))), Intent::ActionForget);
}

#[test]
fn s_maps_to_sync() {
    // spec: TUI-22
    assert_eq!(key_to_intent(key(KeyCode::Char('s'))), Intent::ActionSync);
}

#[test]
fn u_maps_to_upgrade() {
    // spec: TUI-22
    assert_eq!(
        key_to_intent(key(KeyCode::Char('u'))),
        Intent::ActionUpgrade
    );
}

#[test]
fn m_maps_to_meld() {
    // spec: TUI-21
    assert_eq!(key_to_intent(key(KeyCode::Char('m'))), Intent::ActionMeld);
}

#[test]
fn shift_m_maps_to_unmeld() {
    // spec: TUI-21 - unmeld is `M` (Shift-m), pairing with lowercase `m` meld.
    assert_eq!(
        key_to_intent(key_mod(KeyCode::Char('M'), KeyModifiers::SHIFT)),
        Intent::ActionUnmeld
    );
}

#[test]
fn y_maps_to_confirm_action() {
    // spec: TUI-24
    assert_eq!(
        key_to_intent(key(KeyCode::Char('y'))),
        Intent::ConfirmAction
    );
}

#[test]
fn n_maps_to_cancel_action() {
    // spec: TUI-24
    assert_eq!(key_to_intent(key(KeyCode::Char('n'))), Intent::CancelAction);
}

#[test]
fn printable_char_becomes_search_char() {
    // spec: TUI-14
    assert_eq!(
        key_to_intent(key(KeyCode::Char('r'))),
        Intent::SearchChar('r')
    );
    assert_eq!(
        key_to_intent(key(KeyCode::Char('0'))),
        Intent::SearchChar('0')
    );
}

// spec: TUI-30 - spec-input intents are defined in the enum and match the
// expected variants (the event loop dispatches them when spec_input_active).
#[test]
fn spec_input_intents_are_distinct_and_constructible() {
    // spec: TUI-30
    // Verify the spec-input intents exist and compare equal to themselves.
    let char_intent = Intent::SpecInputChar('a');
    let bs_intent = Intent::SpecInputBackspace;
    assert_eq!(char_intent, Intent::SpecInputChar('a'));
    assert_ne!(char_intent, Intent::SpecInputChar('b'));
    assert_eq!(bs_intent, Intent::SpecInputBackspace);
}

#[test]
fn preview_ready_and_error_intents_carry_payload() {
    // spec: TUI-31
    let ready = Intent::PreviewReady {
        meld: Box::new(crate::cli::MeldArgs {
            repo: Some("github.com/a/b".to_string()),
            ..Default::default()
        }),
        name: "github.com/a/b".to_string(),
        items: vec!["skill:x".to_string()],
    };
    let err = Intent::PreviewError {
        message: "clone failed".to_string(),
    };
    // These must not equal each other or their components.
    assert_ne!(std::mem::discriminant(&ready), std::mem::discriminant(&err));
    if let Intent::PreviewReady { meld, name, items } = &ready {
        assert_eq!(meld.repo.as_deref(), Some("github.com/a/b"));
        assert_eq!(name, "github.com/a/b");
        assert_eq!(items, &["skill:x"]);
    } else {
        panic!("expected PreviewReady");
    }
    if let Intent::PreviewError { message } = &err {
        assert_eq!(message, "clone failed");
    } else {
        panic!("expected PreviewError");
    }
}

// --- TUI-23: lobe management key bindings ---

#[test]
fn question_mark_maps_to_toggle_help() {
    // spec: TUI-64 - `?` opens the keymap help overlay, both with and
    // without the SHIFT modifier a terminal may report for it.
    assert_eq!(key_to_intent(key(KeyCode::Char('?'))), Intent::ToggleHelp);
    assert_eq!(
        key_to_intent(key_mod(KeyCode::Char('?'), KeyModifiers::SHIFT)),
        Intent::ToggleHelp
    );
}

#[test]
fn shift_c_maps_to_action_lobes() {
    // spec: TUI-23 CLI-111 - `C` (Shift+C) opens the lobes modal.
    assert_eq!(
        key_to_intent(key_mod(KeyCode::Char('C'), KeyModifiers::SHIFT)),
        Intent::ActionLobes
    );
}

#[test]
fn lobe_input_intents_are_distinct_and_constructible() {
    // spec: TUI-23 CLI-112 CLI-113 - lobe-input intents exist and are comparable.
    let char_intent = Intent::LobeInputChar('x');
    let bs_intent = Intent::LobeInputBackspace;
    assert_eq!(char_intent, Intent::LobeInputChar('x'));
    assert_ne!(char_intent, Intent::LobeInputChar('y'));
    assert_eq!(bs_intent, Intent::LobeInputBackspace);
}

#[test]
fn action_lobe_add_and_remove_intents_exist() {
    // spec: TUI-23 CLI-112 CLI-113 - ActionLobeAdd and ActionLobeRemove are
    // distinct Intent variants (used from the lobes modal, not from global keys).
    assert_ne!(
        std::mem::discriminant(&Intent::ActionLobeAdd),
        std::mem::discriminant(&Intent::ActionLobeRemove)
    );
    assert_ne!(
        std::mem::discriminant(&Intent::ActionLobeAdd),
        std::mem::discriminant(&Intent::ActionLobes)
    );
}
