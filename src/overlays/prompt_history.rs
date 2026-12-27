use crate::keymap::{self, InputContext};
use crate::review::{count_label, SavedPrompt, Store};
use crate::theme::Theme;
use crate::ui::centered_rect;
use color_eyre::Result;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::path::Path;

pub const WORKED: &str = "worked";
pub const DID_NOT_WORK: &str = "didn't work";

pub struct PromptHistoryState {
    pub entries: Vec<SavedPrompt>,
    pub selected: usize,
}

impl PromptHistoryState {
    /// Returns None when no prompt has been sent yet.
    pub fn open(store: &Store) -> Result<Option<Self>> {
        let entries = store.prompts()?;
        Ok((!entries.is_empty()).then_some(Self {
            entries,
            selected: 0,
        }))
    }

    pub fn selected_entry(&self) -> Option<&SavedPrompt> {
        self.entries.get(self.selected)
    }

    /// Set the result of the selected prompt, or clear it if it was already set.
    pub fn toggle_result(&mut self, store: &Store, result: &str) -> Result<()> {
        let Some(entry) = self.entries.get_mut(self.selected) else {
            return Ok(());
        };
        let new = if entry.get("result") == result {
            ""
        } else {
            result
        };
        store.rate(entry, new)
    }
}

pub fn render(state: &PromptHistoryState, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(90, 80, frame.area());
    frame.render_widget(Clear, area);
    let [list_area, detail_area] =
        Layout::vertical([Constraint::Percentage(40), Constraint::Fill(1)]).areas(area);

    let count = |result| {
        let matches = |e: &&SavedPrompt| e.get("result") == result;
        state.entries.iter().filter(matches).count()
    };
    let block = Block::default()
        .title(format!(
            " Sent prompts ({}: {} worked, {} didn't) ",
            state.entries.len(),
            count(WORKED),
            count(DID_NOT_WORK)
        ))
        .title_bottom(keymap::hint_line(InputContext::PromptHistory, theme))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.magenta))
        .style(Style::default().bg(theme.bg));
    let items: Vec<ListItem> = state
        .entries
        .iter()
        .map(|e| {
            let (mark, color) = match e.get("result") {
                WORKED => ("✓", theme.green),
                DID_NOT_WORK => ("✗", theme.red),
                _ => ("·", theme.fg_dim),
            };
            let worktree = Path::new(e.get("worktree"))
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {mark} "), Style::default().fg(color)),
                Span::styled(
                    format!("{}  ", e.get("sent")),
                    Style::default().fg(theme.fg_dim),
                ),
                Span::styled(format!("{worktree} "), Style::default().fg(theme.blue)),
                Span::styled(
                    format!("{}  ", e.get("branch")),
                    Style::default().fg(theme.cyan),
                ),
                Span::styled(
                    e.get("comments")
                        .parse()
                        .map(count_label)
                        .unwrap_or_default(),
                    Style::default().fg(theme.fg),
                ),
            ]))
        })
        .collect();
    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .bg(theme.selection_bg)
            .add_modifier(Modifier::BOLD),
    );
    let mut list_state = ListState::default();
    list_state.select(Some(state.selected));
    frame.render_stateful_widget(list, list_area, &mut list_state);

    if let Some(entry) = state.selected_entry() {
        let text = entry.prompt.replace('\t', "    ");
        let detail = Paragraph::new(text)
            .style(Style::default().fg(theme.fg))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(format!(" {} ", entry.file.display()))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.fg_dim))
                    .style(Style::default().bg(theme.bg)),
            );
        frame.render_widget(detail, detail_area);
    }
}
