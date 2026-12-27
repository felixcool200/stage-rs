use crate::git::{GitRepo, StashEntry};
use crate::keymap::{self, InputContext};
use crate::theme::Theme;
use crate::ui::centered_rect;
use color_eyre::Result;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState};
use ratatui::Frame;

pub struct StashListState {
    pub entries: Vec<StashEntry>,
    pub selected: usize,
}

impl StashListState {
    /// `Ok(None)` means there are no stashes yet — the caller should set a
    /// "No stashes" status and not open the overlay. `Err(_)` propagates the
    /// underlying git error.
    pub fn open(repo: &mut GitRepo) -> Result<Option<Self>> {
        let entries = repo.stash_list()?;
        if entries.is_empty() {
            Ok(None)
        } else {
            Ok(Some(Self {
                entries,
                selected: 0,
            }))
        }
    }

    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if self.selected < self.entries.len().saturating_sub(1) {
            self.selected += 1;
        }
    }
}

pub fn render(state: &StashListState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(70, 50, frame.area());
    frame.render_widget(Clear, area);

    let mut title_spans = vec![Span::from(format!(" Stashes ({}) ", state.entries.len()))];
    title_spans.extend(keymap::hint_line(InputContext::StashList, theme).spans);
    title_spans.push(Span::from(" "));

    let block = Block::default()
        .title(Line::from(title_spans))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.magenta))
        .style(Style::default().bg(theme.bg));

    let items: Vec<ListItem> = state
        .entries
        .iter()
        .map(|e| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!("stash@{{{}}} ", e.index),
                    Style::default()
                        .fg(theme.yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(&e.message, Style::default().fg(theme.fg)),
            ]))
        })
        .collect();

    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .bg(theme.fg_dim)
            .add_modifier(Modifier::BOLD),
    );

    let mut list_state = ListState::default();
    list_state.select(Some(state.selected));
    frame.render_stateful_widget(list, area, &mut list_state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    /// Build a TestRepo with `count` stashes, plus a GitRepo wrapper on it.
    fn setup(count: usize) -> (TestRepo, GitRepo) {
        let mut tr = TestRepo::with_initial_commit();
        for i in 0..count {
            tr.write_file(&format!("scratch_{i}.txt"), "content\n");
            tr.stash(&format!("stash {i}"));
        }
        let repo = GitRepo::open(&tr.path_str()).expect("open repo");
        (tr, repo)
    }

    #[test]
    fn test_open_returns_none_when_no_stashes() {
        let (_tr, mut repo) = setup(0);
        let result = StashListState::open(&mut repo).expect("open ok");
        assert!(result.is_none());
    }

    #[test]
    fn test_open_returns_state_with_entries() {
        let (_tr, mut repo) = setup(2);
        let state = StashListState::open(&mut repo)
            .expect("open ok")
            .expect("non-empty");
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_move_up_clamps_at_zero() {
        let (_tr, mut repo) = setup(2);
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        assert_eq!(state.selected, 0);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn test_move_down_clamps_at_last_entry() {
        let (_tr, mut repo) = setup(2);
        let mut state = StashListState::open(&mut repo).unwrap().unwrap();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_down(); // already at last; stays
        assert_eq!(state.selected, 1);
    }
}
