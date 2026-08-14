use crate::app::AppExitInfo;
use crate::app::ExitReason;
use crate::render::renderable::ColumnRenderable;
use crate::render::renderable::Renderable;
use crate::tui::FrameRequester;
use crate::tui::Tui;
use crate::tui::TuiEvent;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;
use ratatui::prelude::Buffer;
use ratatui::prelude::Rect;
use ratatui::prelude::Stylize as _;
use ratatui::prelude::Widget;
use ratatui::text::Line;
use ratatui::widgets::Clear;
use ratatui::widgets::WidgetRef;
use tokio_stream::StreamExt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorktreeExitAction {
    Keep,
    Remove,
}

#[derive(Debug)]
pub struct WorktreeAppExitInfo {
    pub exit_info: AppExitInfo,
    pub worktree_exit_action: WorktreeExitAction,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorktreeExitPrompt {
    #[default]
    Disabled,
    Enabled,
}

pub(crate) fn should_run_worktree_exit_prompt(
    prompt: WorktreeExitPrompt,
    app_result: &color_eyre::Result<AppExitInfo>,
) -> bool {
    match (prompt, app_result) {
        (WorktreeExitPrompt::Disabled, _) => false,
        (WorktreeExitPrompt::Enabled, Ok(exit_info)) => match &exit_info.exit_reason {
            ExitReason::UserRequested => true,
            ExitReason::Fatal(_) => false,
        },
        (WorktreeExitPrompt::Enabled, Err(_)) => false,
    }
}

pub(crate) async fn run_worktree_exit_prompt(tui: &mut Tui) -> WorktreeExitAction {
    let events = tui.event_stream();
    tokio::pin!(events);
    let mut screen = WorktreeExitPromptScreen::new(tui.frame_requester());
    if let Err(err) = draw_prompt(tui, &screen) {
        tracing::warn!(error = %err, "failed to draw worktree exit prompt");
        return WorktreeExitAction::Keep;
    }

    while screen.selection.is_none() {
        let Some(event) = events.next().await else {
            break;
        };
        if let Err(err) = tui.screen_size_for_event(&event) {
            tracing::warn!(error = %err, "failed to read worktree exit prompt screen size");
            return WorktreeExitAction::Keep;
        }
        match event {
            TuiEvent::Key(key_event) => screen.handle_key(key_event),
            TuiEvent::Paste(_) => {}
            TuiEvent::Draw | TuiEvent::Resume | TuiEvent::Resize(_) => {
                if let Err(err) = draw_prompt(tui, &screen) {
                    tracing::warn!(error = %err, "failed to draw worktree exit prompt");
                    return WorktreeExitAction::Keep;
                }
            }
        }
    }

    screen.selection.unwrap_or(WorktreeExitAction::Keep)
}

fn draw_prompt(tui: &mut Tui, screen: &WorktreeExitPromptScreen) -> std::io::Result<()> {
    tui.draw(u16::MAX, |frame| {
        frame.render_widget_ref(screen, frame.area());
    })
}

struct WorktreeExitPromptScreen {
    request_frame: FrameRequester,
    highlighted: WorktreeExitAction,
    selection: Option<WorktreeExitAction>,
}

impl WorktreeExitPromptScreen {
    fn new(request_frame: FrameRequester) -> Self {
        Self {
            request_frame,
            highlighted: WorktreeExitAction::Keep,
            selection: None,
        }
    }

    fn handle_key(&mut self, key_event: KeyEvent) {
        if key_event.kind == KeyEventKind::Release {
            return;
        }
        if key_event.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key_event.code, KeyCode::Char('c') | KeyCode::Char('d'))
        {
            self.select(WorktreeExitAction::Keep);
            return;
        }
        match key_event.code {
            KeyCode::Up | KeyCode::Down => {
                self.highlighted = match self.highlighted {
                    WorktreeExitAction::Keep => WorktreeExitAction::Remove,
                    WorktreeExitAction::Remove => WorktreeExitAction::Keep,
                };
                self.request_frame.schedule_frame();
            }
            KeyCode::Enter => self.select(self.highlighted),
            _ => {}
        }
    }

    fn select(&mut self, selection: WorktreeExitAction) {
        self.selection = Some(selection);
    }
}

impl WidgetRef for &WorktreeExitPromptScreen {
    fn render_ref(&self, area: Rect, buf: &mut Buffer) {
        Clear.render(area, buf);
        let mut column = ColumnRenderable::new();
        column.push(Line::from("Keep the worktree?".bold()));
        column.push("");
        for action in [WorktreeExitAction::Keep, WorktreeExitAction::Remove] {
            let label = match action {
                WorktreeExitAction::Keep => "Keep",
                WorktreeExitAction::Remove => "Remove",
            };
            let line = format!(
                "{}{label}",
                if self.highlighted == action {
                    "> "
                } else {
                    "  "
                }
            );
            column.push(if self.highlighted == action {
                Line::from(line.cyan())
            } else {
                Line::from(line)
            });
        }
        column.push("");
        column.push("Use ↑/↓ to move, enter to confirm".dim());
        column.render(area, buf);
    }
}

#[cfg(test)]
#[path = "worktree_exit_prompt_tests.rs"]
mod tests;
