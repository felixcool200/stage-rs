use crate::theme::Theme;
use crate::ui::{centered_rect, render_list};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use ratatui::layout::{Constraint, Layout, Position};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, ListItem, Paragraph};
use ratatui::Frame;
use std::cmp::Reverse;
use std::collections::HashSet;

/// Finds any file in the worktree by typing parts of its path, with the same
/// fuzzy matching as Helix.
pub struct FilePickerState {
    /// The changed files, then the rest
    files: Vec<String>,
    changed: usize,
    query: String,
    /// Indexes into `files`, the best match first
    matches: Vec<usize>,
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
            matches: (0..files.len()).collect(),
            files,
            changed,
            query: String::new(),
            selected: 0,
        }
    }

    fn search(&mut self) {
        // As in Helix: capitals only matter if you type them
        let pattern = Pattern::parse(&self.query, CaseMatching::Smart, Normalization::Smart);
        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let mut buf = Vec::new();
        let mut scored: Vec<(u32, usize)> = self
            .files
            .iter()
            .enumerate()
            .filter_map(|(i, file)| {
                let score = pattern.score(Utf32Str::new(file, &mut buf), &mut matcher)?;
                Some((score, i))
            })
            .collect();
        // Equal scores keep their order, so changed files stay ahead
        scored.sort_by_key(|&(score, _)| Reverse(score));
        self.matches = scored.into_iter().map(|(_, i)| i).collect();
        self.selected = 0;
    }

    pub fn handle_event(&mut self, event: &Event) -> PickerAction {
        let key = match event {
            Event::Key(key) => key,
            Event::Paste(text) => {
                // Not the line break after a copied path
                self.query.extend(text.chars().filter(|c| !c.is_control()));
                self.search();
                return PickerAction::Continue;
            }
            _ => return PickerAction::Continue,
        };
        if key.kind != KeyEventKind::Press {
            return PickerAction::Continue;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => return PickerAction::Cancel,
            KeyCode::Char('c') if ctrl => return PickerAction::Cancel,
            KeyCode::Enter => {
                if let Some(&i) = self.matches.get(self.selected) {
                    return PickerAction::Open(self.files[i].clone());
                }
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => {
                let last = self.matches.len().saturating_sub(1);
                self.selected = (self.selected + 1).min(last);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.search();
            }
            KeyCode::Char(ch) if !ctrl => {
                self.query.push(ch);
                self.search();
            }
            _ => {}
        }
        PickerAction::Continue
    }
}

pub fn render(state: &FilePickerState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(80, 70, frame.area());
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(format!(
            " Find file ({} of {}) ",
            state.matches.len(),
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

    // Only build the rows on screen: a repository can have very many files
    let height = list_area.height as usize;
    let top = (state.selected + 1).saturating_sub(height);
    let visible = state.matches.iter().skip(top).take(height);
    let items = visible.map(|&i| {
        let changed = i < state.changed;
        let color = if changed { theme.yellow } else { theme.fg };
        ListItem::new(state.files[i].as_str()).style(Style::default().fg(color))
    });
    let selected = state.selected - top;
    render_list(
        items.collect(),
        Block::new(),
        selected,
        theme,
        frame,
        list_area,
    );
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
        assert_eq!(picker.files, ["z.rs", "new.rs", "a.rs"]);
        assert_eq!(picker.changed, 2);
    }

    #[test]
    fn test_fuzzy_search_puts_the_best_match_first() {
        let files = ["src/ui/status_bar.rs", "src/git/status.rs", "Cargo.toml"].map(String::from);
        let mut picker = FilePickerState::new(vec![], files.to_vec());
        for (query, expected) in [
            (
                "",
                vec!["src/ui/status_bar.rs", "src/git/status.rs", "Cargo.toml"],
            ),
            ("gitstat", vec!["src/git/status.rs"]),
            ("stbar", vec!["src/ui/status_bar.rs"]),
            (
                "status.rs",
                vec!["src/git/status.rs", "src/ui/status_bar.rs"],
            ),
            ("bar ui", vec!["src/ui/status_bar.rs"]),
            ("cargo", vec!["Cargo.toml"]),
            ("CARGO", vec![]),
        ] {
            picker.query = query.into();
            picker.search();
            let found: Vec<_> = picker.matches.iter().map(|&i| &picker.files[i]).collect();
            assert_eq!(found, expected, "{query:?}");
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

        let mut picker = FilePickerState::new(vec![], files.to_vec());
        picker.handle_event(&Event::Paste("src/ui.rs\n".into()));
        let enter = Event::Key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            picker.handle_event(&enter),
            PickerAction::Open("src/ui.rs".into())
        );
    }
}
