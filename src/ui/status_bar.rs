use crate::app::{App, Panel};
use crate::keymap;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub fn render_header(app: &App, frame: &mut Frame, area: Rect) {
    let branch = &app.branch_name;
    let file_count = app.file_entries.len();

    let (ahead, behind) = app.ahead_behind;
    let mut ab_parts = Vec::new();
    if ahead > 0 {
        ab_parts.push(format!("↑{ahead}"));
    }
    if behind > 0 {
        ab_parts.push(format!("↓{behind}"));
    }
    let ab_str = if ab_parts.is_empty() {
        String::new()
    } else {
        format!(" {}", ab_parts.join(" "))
    };

    let worktree = app
        .repo
        .workdir()
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let review = match app.comments.len() {
        0 => String::new(),
        n => format!(" ●{n} to send "),
    };

    let line = Line::from(vec![
        Span::styled(
            format!(" {worktree} "),
            Style::default()
                .fg(app.theme.black)
                .bg(app.theme.blue)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {branch}{ab_str} "),
            Style::default()
                .fg(app.theme.black)
                .bg(app.theme.cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {file_count} changes "),
            Style::default().fg(app.theme.fg).bg(app.theme.fg_dim),
        ),
        Span::styled(review, Style::default().fg(app.theme.yellow)),
        Span::styled(
            "  Space: commands  q: quit ",
            Style::default().fg(app.theme.fg_dim),
        ),
    ]);

    frame.render_widget(
        Paragraph::new(line).style(Style::default().bg(app.theme.bg)),
        area,
    );
}

pub fn render_footer(app: &App, frame: &mut Frame, area: Rect) {
    let (mode_label, mode_color) = match app.active_panel {
        Panel::FileList => ("FILES", app.theme.blue),
        Panel::DiffView if app.is_selecting() => ("SELECT", app.theme.yellow),
        Panel::DiffView => ("DIFF", app.theme.blue),
    };

    let mut spans = vec![Span::styled(
        format!(" {mode_label} "),
        Style::default()
            .fg(app.theme.black)
            .bg(mode_color)
            .add_modifier(Modifier::BOLD),
    )];

    if app.is_selecting() {
        spans.push(Span::styled(
            format!(" {} ", app.selection_label()),
            Style::default().fg(app.theme.fg),
        ));
    } else if let Some(ds) = &app.diff_state {
        spans.push(Span::styled(
            format!(" {} ", ds.file_path),
            Style::default().fg(app.theme.fg),
        ));
        if !ds.hunks.is_empty() {
            spans.push(Span::styled(
                format!("hunk {}/{} ", ds.current_hunk + 1, ds.hunks.len()),
                Style::default().fg(app.theme.cyan),
            ));
        }
    }

    if let Some(msg) = &app.status_message {
        spans.push(Span::styled(
            format!(" | {msg}"),
            Style::default().fg(app.theme.yellow),
        ));
    }

    spans.push(Span::styled(" | ", Style::default().fg(app.theme.fg_dim)));
    spans.extend(keymap::hint_line(app.panel_context(), &app.theme).spans);

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(app.theme.bg)),
        area,
    );
}
