//! What finding a file and searching in files have in common: a list that
//! follows what is typed above it.

use crate::theme::Theme;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

#[derive(Debug, PartialEq, Eq)]
pub enum PickerAction {
    Continue,
    /// The query changed
    Search,
    /// Go to the selected row
    Open,
    Cancel,
}

/// Type, paste, or delete at the end of the query, or move in its list of `count`.
pub fn handle_event(
    query: &mut String,
    selected: &mut usize,
    count: usize,
    event: &Event,
) -> PickerAction {
    let key = match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => key,
        Event::Paste(text) => {
            // Not the line break after a copied path
            query.extend(text.chars().filter(|c| !c.is_control()));
            return PickerAction::Search;
        }
        _ => return PickerAction::Continue,
    };
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Esc => return PickerAction::Cancel,
        // AltGr characters arrive as Ctrl+Alt on some terminals
        KeyCode::Char(ch) if ctrl == alt => query.push(ch),
        KeyCode::Char('c') if ctrl => return PickerAction::Cancel,
        KeyCode::Backspace => {
            query.pop();
        }
        KeyCode::Enter => return PickerAction::Open,
        KeyCode::Up => {
            *selected = selected.saturating_sub(1);
            return PickerAction::Continue;
        }
        KeyCode::Down => {
            *selected = (*selected + 1).min(count.saturating_sub(1));
            return PickerAction::Continue;
        }
        _ => return PickerAction::Continue,
    }
    PickerAction::Search
}

/// Draw the window with the query. Returns the area for the list.
pub fn render(title: &str, query: &str, theme: &Theme, frame: &mut Frame, area: Rect) -> Rect {
    let block = Block::default()
        .title(format!(" {title} "))
        .title_bottom(" Type to search  ↑/↓:navigate  Enter:open  Esc:close ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.cyan))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [query_area, list_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);

    let line = Line::from(vec![
        Span::styled("/ ", Style::default().fg(theme.yellow)),
        Span::styled(query, Style::default().fg(theme.fg)),
    ]);
    let cursor_x = query_area.x + line.width() as u16;
    frame.render_widget(Paragraph::new(line), query_area);
    if cursor_x < query_area.right() {
        frame.set_cursor_position(Position::new(cursor_x, query_area.y));
    }
    list_area
}
