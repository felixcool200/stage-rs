use crate::overlays::file_picker::PickerAction;
use crate::text_input::edit_query;
use crate::theme::Theme;
use crate::ui::{centered_rect, render_query};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, Borders, Clear};
use ratatui::Frame;

/// Asks for a text to search for in the project's files.
pub fn handle_event(query: &mut String, event: &Event) -> PickerAction {
    if edit_query(query, event) {
        return PickerAction::Continue;
    }
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
            KeyCode::Esc => PickerAction::Cancel,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                PickerAction::Cancel
            }
            KeyCode::Enter if !query.trim().is_empty() => {
                PickerAction::Search(std::mem::take(query))
            }
            _ => PickerAction::Continue,
        },
        _ => PickerAction::Continue,
    }
}

pub fn render(query: &str, theme: &Theme, frame: &mut Frame) {
    let area = Rect {
        height: 3,
        ..centered_rect(80, 70, frame.area())
    }
    .intersection(frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" Search in files ")
        .title_bottom(" Enter:search  Esc:close ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.cyan))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    render_query(query, theme, frame, inner);
}
