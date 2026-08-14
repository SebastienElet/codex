use super::*;
use crate::Cli;
use crate::app::AppExitInfo;
use crate::app::ExitReason;
use crate::test_backend::VT100Backend;
use crate::tui::FrameRequester;
use clap::Parser;
use codex_protocol::ThreadId;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;
use pretty_assertions::assert_eq;
use ratatui::Terminal;
use ratatui::widgets::FrameExt;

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

fn app_exit_info(exit_reason: ExitReason) -> AppExitInfo {
    AppExitInfo {
        token_usage: Default::default(),
        thread_id: None::<ThreadId>,
        resume_hint: None,
        update_action: None,
        exit_reason,
    }
}

#[test]
fn cli_parsing_does_not_require_worktree_prompt_state() {
    let cli = Cli::try_parse_from(["codex"]).expect("parse cli");
    assert_eq!(cli.prompt, None);
}

#[test]
fn worktree_exit_prompt_is_skipped_when_disabled_for_user_exit() {
    let result = Ok(app_exit_info(ExitReason::UserRequested));

    assert!(!should_run_worktree_exit_prompt(
        WorktreeExitPrompt::Disabled,
        &result
    ));
}

#[test]
fn worktree_exit_prompt_runs_when_enabled_for_user_exit() {
    let result = Ok(app_exit_info(ExitReason::UserRequested));

    assert!(should_run_worktree_exit_prompt(
        WorktreeExitPrompt::Enabled,
        &result
    ));
}

#[test]
fn worktree_exit_prompt_is_skipped_when_enabled_for_fatal_exit() {
    let result = Ok(app_exit_info(ExitReason::Fatal("fatal".to_string())));

    assert!(!should_run_worktree_exit_prompt(
        WorktreeExitPrompt::Enabled,
        &result
    ));
}

#[test]
fn worktree_exit_prompt_is_skipped_when_enabled_for_error() {
    let result = Err(color_eyre::eyre::eyre!("error"));

    assert!(!should_run_worktree_exit_prompt(
        WorktreeExitPrompt::Enabled,
        &result
    ));
}

#[test]
fn worktree_app_exit_info_transports_exit_info_and_action() {
    let wrapped = WorktreeAppExitInfo {
        exit_info: app_exit_info(ExitReason::UserRequested),
        worktree_exit_action: WorktreeExitAction::Remove,
    };

    assert!(matches!(
        wrapped.exit_info.exit_reason,
        ExitReason::UserRequested
    ));
    assert_eq!(wrapped.worktree_exit_action, WorktreeExitAction::Remove);
}
