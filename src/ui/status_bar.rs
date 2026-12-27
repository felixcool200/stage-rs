use crate::app::{App, Panel};
use crate::keymap::{self, InputContext};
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
    let mode_label = match app.active_panel {
        Panel::FileList => "FILES",
        Panel::DiffView => "DIFF",
    };

    let mut spans = vec![Span::styled(
        format!(" {mode_label} "),
        Style::default()
            .fg(app.theme.black)
            .bg(app.theme.blue)
            .add_modifier(Modifier::BOLD),
    )];

    if let Some(ds) = &app.diff_state {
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

    let ctx = match app.active_panel {
        Panel::FileList => InputContext::FileList,
        Panel::DiffView if app.conflict_state.is_some() => InputContext::ConflictNav,
        Panel::DiffView => InputContext::DiffView,
    };
    spans.push(Span::styled(" | ", Style::default().fg(app.theme.fg_dim)));
    spans.extend(keymap::hint_line(ctx, &app.theme).spans);

    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(app.theme.bg)),
        area,
    );
}
