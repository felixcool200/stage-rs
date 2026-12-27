use crate::git::{GitRepo, WorktreeEntry};
use crate::keymap::{self, InputContext};
use crate::theme::Theme;
use crate::ui::centered_rect;
use color_eyre::Result;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState};
use ratatui::Frame;
use std::path::{Path, PathBuf};

pub struct WorktreeListState {
    pub entries: Vec<WorktreeEntry>,
    pub selected: usize,
}

impl WorktreeListState {
    /// Opens with the worktree currently being viewed selected.
    pub fn open(repo: &GitRepo) -> Result<Self> {
        let entries = repo.list_worktrees()?;
        let selected = entries.iter().position(|e| e.is_current).unwrap_or(0);
        Ok(Self { entries, selected })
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

    pub fn selected_entry(&self) -> Option<&WorktreeEntry> {
        self.entries.get(self.selected)
    }
}

pub fn render(state: &WorktreeListState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(80, 50, frame.area());
    frame.render_widget(Clear, area);

    let mut title_spans = vec![Span::from(format!(" Worktrees ({}) ", state.entries.len()))];
    title_spans.extend(keymap::hint_line(InputContext::WorktreeList, theme).spans);
    title_spans.push(Span::from(" "));

    let block = Block::default()
        .title(Line::from(title_spans))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.blue))
        .style(Style::default().bg(theme.bg));

    let name_width = state
        .entries
        .iter()
        .map(|e| e.name.chars().count())
        .max()
        .unwrap_or(0);
    let branch_width = state
        .entries
        .iter()
        .map(|e| e.branch.chars().count())
        .max()
        .unwrap_or(0);

    let items: Vec<ListItem> = state
        .entries
        .iter()
        .map(|e| {
            let marker = if e.is_current { "* " } else { "  " };
            let name_color = if e.is_current { theme.green } else { theme.fg };
            ListItem::new(Line::from(vec![
                Span::styled(marker, Style::default().fg(theme.green)),
                Span::styled(
                    format!("{:<name_width$}  ", e.name),
                    Style::default().fg(name_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<branch_width$}  ", e.branch),
                    Style::default().fg(theme.cyan),
                ),
                Span::styled(display_path(&e.path), Style::default().fg(theme.fg_dim)),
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

/// Show paths under $HOME as `~/...` so the distinguishing tail fits.
fn display_path(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_helpers::TestRepo;

    #[test]
    fn test_open_selects_current_worktree() {
        let tr = TestRepo::with_initial_commit();
        let (_dir, wt_path) = tr.add_worktree("feature-wt");
        let repo = GitRepo::open(&wt_path.to_string_lossy()).unwrap();

        let state = WorktreeListState::open(&repo).unwrap();

        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.selected_entry().unwrap().name, "feature-wt");
    }

    #[test]
    fn test_move_clamps_at_both_ends() {
        let tr = TestRepo::with_initial_commit();
        let (_dir, _wt_path) = tr.add_worktree("feature-wt");
        let repo = GitRepo::open(&tr.path_str()).unwrap();
        let mut state = WorktreeListState::open(&repo).unwrap();

        state.move_up();
        assert_eq!(state.selected, 0);
        state.move_down();
        state.move_down();
        assert_eq!(state.selected, 1);
    }
}
