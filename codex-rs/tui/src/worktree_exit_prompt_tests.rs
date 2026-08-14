use super::*;
use crate::{test_backend::VT100Backend, tui::FrameRequester};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use pretty_assertions::assert_eq;
use ratatui::{Terminal, widgets::FrameExt};

fn new_prompt() -> WorktreeExitPromptScreen {
    WorktreeExitPromptScreen::new(FrameRequester::test_dummy())
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn worktree_exit_prompt_defaults_to_keep_snapshot() {
    let screen = new_prompt();
    let (width, height) = (50, 7);
    let mut terminal = Terminal::new(VT100Backend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| frame.render_widget_ref(&screen, frame.area()))
        .expect("render worktree exit prompt");
    insta::assert_snapshot!("worktree_exit_prompt_default_keep", terminal.backend());
}

#[test]
fn enter_selects_default_keep() {
    let mut screen = new_prompt();
    screen.handle_key(key(KeyCode::Enter));
    assert_eq!(screen.selection, Some(WorktreeExitAction::Keep));
}

#[test]
fn down_then_enter_selects_remove() {
    let mut screen = new_prompt();
    screen.handle_key(key(KeyCode::Down));
    screen.handle_key(key(KeyCode::Enter));
    assert_eq!(screen.selection, Some(WorktreeExitAction::Remove));
}

#[test]
fn navigation_wraps_between_options() {
    let mut screen = new_prompt();
    screen.handle_key(key(KeyCode::Up));
    assert_eq!(screen.highlighted, WorktreeExitAction::Remove);
    screen.handle_key(key(KeyCode::Down));
    assert_eq!(screen.highlighted, WorktreeExitAction::Keep);
}

#[test]
fn ctrl_c_selects_keep_even_when_remove_is_highlighted() {
    let mut screen = new_prompt();
    screen.handle_key(key(KeyCode::Down));
    screen.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(screen.selection, Some(WorktreeExitAction::Keep));
}

#[test]
fn ctrl_d_and_eof_keep_the_worktree() {
    let mut screen = new_prompt();
    screen.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
    assert_eq!(screen.selection, Some(WorktreeExitAction::Keep));
    assert_eq!(
        new_prompt().selection.unwrap_or(WorktreeExitAction::Keep),
        WorktreeExitAction::Keep
    );
}

#[test]
fn release_is_ignored_before_navigation_and_confirmation() {
    let mut screen = new_prompt();
    screen.handle_key(KeyEvent::new_with_kind(
        KeyCode::Down,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    screen.handle_key(key(KeyCode::Enter));
    assert_eq!(screen.selection, Some(WorktreeExitAction::Keep));
}

#[test]
fn unknown_key_and_escape_do_not_confirm() {
    let mut screen = new_prompt();
    screen.handle_key(key(KeyCode::F(1)));
    screen.handle_key(key(KeyCode::Esc));
    assert_eq!(screen.selection, None);
}
