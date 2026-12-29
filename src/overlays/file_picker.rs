use crate::overlays::picker::{self, PickerAction};
use crate::theme::Theme;
use crate::ui::{centered_rect, render_list};
use crossterm::event::Event;
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use ratatui::style::Style;
use ratatui::widgets::{Block, Clear, ListItem};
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
        let count = self.matches.len();
        let action = picker::handle_event(&mut self.query, &mut self.selected, count, event);
        if action == PickerAction::Search {
            self.search();
        }
        action
    }

    pub fn selected_file(&self) -> Option<&str> {
        let &i = self.matches.get(self.selected)?;
        Some(&self.files[i])
    }
}

pub fn render(state: &FilePickerState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(90, 80, frame.area());
    frame.render_widget(Clear, area);
    let title = format!(
        "Find file ({} of {})",
        state.matches.len(),
        state.files.len()
    );
    let list_area = picker::render(&title, &state.query, theme, frame, area);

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
    use crossterm::event::{KeyCode, KeyEvent};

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
        let press = |picker: &mut FilePickerState, code| {
            picker.handle_event(&Event::Key(KeyEvent::from(code)))
        };

        press(&mut picker, KeyCode::Down);
        press(&mut picker, KeyCode::Down);
        for ch in "app rs".chars() {
            let action = press(&mut picker, KeyCode::Char(ch));
            assert_eq!(action, PickerAction::Search);
        }
        press(&mut picker, KeyCode::Down);
        assert_eq!(press(&mut picker, KeyCode::Enter), PickerAction::Open);
        assert_eq!(picker.selected_file(), Some("src/app.rs"));
        press(&mut picker, KeyCode::Char('z'));
        assert_eq!(picker.selected_file(), None);
        assert_eq!(press(&mut picker, KeyCode::Esc), PickerAction::Cancel);

        let mut picker = FilePickerState::new(vec![], files.to_vec());
        picker.handle_event(&Event::Paste("src/ui.rs\n".into()));
        assert_eq!(picker.selected_file(), Some("src/ui.rs"));
    }
}
