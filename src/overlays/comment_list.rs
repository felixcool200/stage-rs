use crate::keymap::{self, InputContext};
use crate::review::Comment;
use crate::theme::Theme;
use crate::ui::centered_rect;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

/// Draw the comments that haven't been sent, with the selected one in full.
pub fn render(comments: &[Comment], selected: usize, theme: &Theme, frame: &mut Frame) {
    let area = centered_rect(90, 80, frame.area());
    frame.render_widget(Clear, area);
    let [list_area, detail_area] =
        Layout::vertical([Constraint::Percentage(40), Constraint::Fill(1)]).areas(area);

    let block = Block::default()
        .title(format!(" Review comments ({}) ", comments.len()))
        .title_bottom(keymap::hint_line(InputContext::CommentList, theme))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.yellow))
        .style(Style::default().bg(theme.bg));
    let items: Vec<ListItem> = comments
        .iter()
        .map(|c| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!(" {}  ", c.short_location()),
                    Style::default().fg(theme.cyan),
                ),
                Span::styled(
                    c.text.lines().next().unwrap_or_default(),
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
    let mut state = ListState::default();
    state.select(Some(selected));
    frame.render_stateful_widget(list, list_area, &mut state);

    let Some(comment) = comments.get(selected) else {
        return;
    };
    let mut lines: Vec<Line> = comment
        .text
        .lines()
        .map(|l| Line::styled(l, Style::default().fg(theme.fg)))
        .collect();
    lines.push(Line::default());
    lines.extend(comment.excerpt.iter().map(|l| {
        let color = match l.chars().next() {
            Some('+') => theme.green,
            Some('-') => theme.red,
            _ => theme.fg_dim,
        };
        Line::styled(l.replace('\t', "    "), Style::default().fg(color))
    }));
    let detail = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
        Block::default()
            .title(format!(" {} ", comment.label()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.fg_dim))
            .style(Style::default().bg(theme.bg)),
    );
    frame.render_widget(detail, detail_area);
}
