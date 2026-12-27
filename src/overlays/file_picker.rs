use crate::theme::Theme;
use crate::ui::centered_rect;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};
use ratatui::Frame;
use std::collections::HashSet;

/// Whether `path` contains every word of `filter`, ignoring case.
fn matches_filter(path: &str, filter: &str) -> bool {
    let path = path.to_lowercase();
    filter
        .to_lowercase()
        .split_whitespace()
        .all(|word| path.contains(word))
}

/// Finds any file in the worktree by typing parts of its path.
pub struct FilePickerState {
    /// The changed files, then the rest
    files: Vec<String>,
    changed: usize,
    query: String,
    selected: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PickerAction {
    Continue,
    Open(String),
    Cancel,
}

impl FilePickerState {
    pub fn new(changed: Vec<String>, tracked: Vec<String>) -> Self {
        let mut files = changed;
        // A file can be both staged and unstaged
        let mut seen = HashSet::new();
        files.retain(|f| seen.insert(f.clone()));
        let changed = files.len();
        files.extend(tracked.into_iter().filter(|f| !seen.contains(f)));
        Self {
            files,
            changed,
            query: String::new(),
            selected: 0,
        }
    }

    /// Matching files, and whether each has changes.
    fn matches(&self) -> Vec<(&str, bool)> {
        self.files
            .iter()
            .enumerate()
            .filter(|(_, f)| matches_filter(f, &self.query))
            .map(|(i, f)| (f.as_str(), i < self.changed))
            .collect()
    }

    pub fn handle_event(&mut self, event: &Event) -> PickerAction {
        let Event::Key(key) = event else {
            return PickerAction::Continue;
        };
        if key.kind != KeyEventKind::Press {
            return PickerAction::Continue;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return PickerAction::Cancel,
            KeyCode::Char('c') if ctrl => return PickerAction::Cancel,
            KeyCode::Enter => {
                if let Some((file, _)) = self.matches().get(self.selected) {
                    return PickerAction::Open(file.to_string());
                }
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                let last = self.matches().len().saturating_sub(1);
                self.selected = (self.selected + 1).min(last);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.selected = 0;
            }
            KeyCode::Char(ch) if !ctrl => {
                self.query.push(ch);
                self.selected = 0;
            }
            _ => {}
        }
        PickerAction::Continue
    }
}

pub fn render(state: &FilePickerState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(80, 70, frame.area());
    frame.render_widget(Clear, area);
    let matches = state.matches();
    let block = Block::default()
        .title(format!(
            " Find file ({} of {}, changed first) ",
            matches.len(),
            state.files.len()
        ))
        .title_bottom(" Type to filter  ↑/↓:navigate  Enter:open  Esc:close ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.cyan))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [query_area, list_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);

    let query = Line::from(vec![
        Span::styled("/ ", Style::default().fg(theme.yellow)),
        Span::styled(state.query.as_str(), Style::default().fg(theme.fg)),
    ]);
    let cursor_x = query_area.x + query.width() as u16;
    frame.render_widget(Paragraph::new(query), query_area);
    if cursor_x < query_area.right() {
        frame.set_cursor_position(Position::new(cursor_x, query_area.y));
    }

    let items: Vec<ListItem> = matches
        .iter()
        .map(|&(file, changed)| {
            let color = if changed { theme.yellow } else { theme.fg };
            ListItem::new(file).style(Style::default().fg(color))
        })
        .collect();
    let list = List::new(items).highlight_style(
        Style::default()
            .bg(theme.selection_bg)
            .add_modifier(Modifier::BOLD),
    );
    let mut list_state = ListState::default();
    list_state.select(Some(state.selected));
    frame.render_stateful_widget(list, list_area, &mut list_state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    #[test]
    fn test_changed_files_come_first_and_once() {
        let changed = ["z.rs", "new.rs", "z.rs"].map(String::from);
        let tracked = ["a.rs", "z.rs"].map(String::from);
        let picker = FilePickerState::new(changed.to_vec(), tracked.to_vec());
        assert_eq!(
            picker.matches(),
            [("z.rs", true), ("new.rs", true), ("a.rs", false)]
        );
    }

    #[test]
    fn test_matches_filter() {
        for (filter, expected) in [
            ("", true),
            ("main", true),
            ("rs src", true),
            ("MAIN", true),
            ("src lib", false),
        ] {
            assert_eq!(
                matches_filter("src/Main.rs", filter),
                expected,
                "{filter:?}"
            );
        }
    }

    #[test]
    fn test_typing_narrows_the_list_and_enter_opens() {
        let files = ["docs/App.md", "src/app.rs", "src/ui.rs"].map(String::from);
        let mut picker = FilePickerState::new(vec![], files.to_vec());
        let mut press = |code| picker.handle_event(&Event::Key(KeyEvent::from(code)));

        press(KeyCode::Down);
        press(KeyCode::Down);
        for ch in "app rs".chars() {
            assert_eq!(press(KeyCode::Char(ch)), PickerAction::Continue);
        }
        press(KeyCode::Down);
        assert_eq!(
            press(KeyCode::Enter),
            PickerAction::Open("src/app.rs".into())
        );
        press(KeyCode::Char('z'));
        assert_eq!(press(KeyCode::Enter), PickerAction::Continue, "no match");
        assert_eq!(press(KeyCode::Esc), PickerAction::Cancel);
    }
}
