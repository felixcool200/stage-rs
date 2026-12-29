use crate::app::{App, Overlay, WhichKeyEntry};
use crate::keymap::{self, InputContext};
use crate::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, ListItem, Paragraph};
use ratatui::Frame;

pub fn render(app: &App, frame: &mut Frame) {
    let theme = &app.theme;

    // Render which-key popup if open
    if let Some(entries) = &app.which_key {
        render_which_key(frame, entries, theme);
        return;
    }

    // Screen row of the selection: below the header and the panel border
    let row = app.diff_state.as_ref().map_or(0, |ds| {
        ds.selection.rows().end.saturating_sub(ds.scroll) + 1
    }) as u16;
    if let Some(draft) = &app.draft {
        crate::overlays::comment_draft::render(draft, row, theme, frame);
        return;
    }

    match &app.overlay {
        Overlay::None => {}
        Overlay::GitLog { entries, selected } => {
            render_git_log(frame, entries, *selected, theme);
        }
        Overlay::References(state) => {
            crate::overlays::references::render(state, &app.highlighter, theme, frame);
        }
        Overlay::Hover(state) => {
            crate::overlays::hover::render(state, row, &app.highlighter, theme, frame);
        }
        Overlay::Search(query) => {
            crate::overlays::search_prompt::render(query, theme, frame);
        }
        Overlay::CommentList { selected } => {
            crate::overlays::comment_list::render(&app.comments, *selected, theme, frame);
        }
        Overlay::FilePicker(state) => {
            crate::overlays::file_picker::render(state, theme, frame);
        }
        Overlay::PromptHistory(state) => {
            crate::overlays::prompt_history::render(state, theme, frame);
        }
    }
}

fn render_git_log(
    frame: &mut Frame,
    entries: &[crate::git::LogEntry],
    selected: usize,
    theme: &Theme,
) {
    let area = super::centered_rect(80, 70, frame.area());
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(format!(" Git Log ({} commits) ", entries.len()))
        .title_bottom(keymap::hint_line(InputContext::GitLog, theme))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.cyan))
        .style(Style::default().bg(theme.bg));

    let items: Vec<ListItem> = entries
        .iter()
        .map(|e| {
            let mut spans = vec![
                Span::styled(
                    format!("{} ", e.hash),
                    Style::default()
                        .fg(theme.yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{} ", e.date), Style::default().fg(theme.fg_dim)),
                Span::styled(format!("{} ", e.author), Style::default().fg(theme.green)),
            ];
            for r in &e.refs {
                spans.push(Span::styled(
                    format!("({r}) "),
                    Style::default().fg(theme.cyan).add_modifier(Modifier::BOLD),
                ));
            }
            spans.push(Span::styled(&e.message, Style::default().fg(theme.fg)));
            ListItem::new(Line::from(spans))
        })
        .collect();

    super::render_list(items, block, selected, theme, frame, area);
}

fn render_which_key(frame: &mut Frame, entries: &[WhichKeyEntry], theme: &Theme) {
    let cols = 3;
    let rows = entries.len().div_ceil(cols);
    let popup_height = rows as u16 + 2; // +2 for borders
    let area = frame.area();

    // Position at the bottom of the screen
    let popup_area = Rect {
        x: area.x,
        y: area.height.saturating_sub(popup_height + 1), // +1 for footer
        width: area.width,
        height: popup_height,
    };

    frame.render_widget(Clear, popup_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.fg_dim))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(popup_area);
    frame.render_widget(block, popup_area);

    let col_width = inner.width as usize / cols;

    let mut lines: Vec<Line> = Vec::new();
    for row in 0..rows {
        let mut spans = Vec::new();
        for col in 0..cols {
            let idx = row + col * rows;
            if let Some(entry) = entries.get(idx) {
                spans.push(Span::styled(
                    format!(" {}", entry.key),
                    Style::default().fg(theme.cyan).add_modifier(Modifier::BOLD),
                ));
                let label = format!(" {}", entry.label);
                let pad = col_width.saturating_sub(2 + entry.label.len());
                spans.push(Span::styled(label, Style::default().fg(theme.fg)));
                spans.push(Span::raw(" ".repeat(pad)));
            }
        }
        lines.push(Line::from(spans));
    }

    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, inner);
}
