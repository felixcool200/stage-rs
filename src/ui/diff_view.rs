use crate::app::{App, DiffState, Panel};
use crate::git::{DiffLine, DiffLineKind, DiffSource};
use crate::lsp;
use crate::review;
use crate::syntax;
use crate::theme::Theme;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render_left(app: &App, frame: &mut Frame, area: Rect) {
    let theme = &app.theme;
    let block = Block::default()
        .title(" Before ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.fg_dim))
        .style(Style::default().bg(theme.bg));

    let Some(ds) = &app.diff_state else {
        let text = if app.large_file_skipped.is_some() {
            ""
        } else {
            "Select a file to view diff"
        };
        let placeholder = Paragraph::new(text).block(block);
        frame.render_widget(placeholder, area);
        return;
    };

    let visible_height = area.height.saturating_sub(2) as usize;
    let is_focused = app.active_panel == Panel::DiffView;

    let blame_data = if app.show_blame {
        app.blame_data.as_deref()
    } else {
        None
    };

    let lines: Vec<Line> = ds
        .left_lines
        .iter()
        .enumerate()
        .skip(ds.scroll)
        .take(visible_height)
        .map(|(i, dl)| {
            let highlight = get_line_highlight(ds, i, is_focused);
            let line_num = line_number(app, ds, i, dl);
            let (num_style, text_style) = line_styles(&dl.kind, &highlight, theme);

            let mut spans = Vec::new();

            // Show blame annotation if enabled
            if let Some(blame) = blame_data {
                let blame_line = dl.line_no.and_then(|n| blame.get(n - 1));
                if let Some(bl) = blame_line {
                    let annotation = format!("{} {:>8} ", bl.hash, truncate_str(&bl.author, 8));
                    spans.push(Span::styled(annotation, Style::default().fg(theme.fg_dim)));
                } else {
                    spans.push(Span::styled("                  ", Style::default()));
                }
            }

            spans.push(Span::styled(line_num, num_style));
            let visible = skip_chars(&dl.content, ds.h_scroll);
            push_highlighted_content(app, visible, &dl.kind, text_style, &mut spans);
            Line::from(spans)
        })
        .collect();

    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, area);
    highlight_selection(ds, theme, frame, area);
}

/// Colour the selected rows from border to border, so that blank lines and the
/// side without text show up as selected too.
fn highlight_selection(ds: &DiffState, theme: &Theme, frame: &mut Frame, panel: Rect) {
    let Some(selection) = &ds.selection else {
        return;
    };
    let inner = panel.inner(Margin::new(1, 1));
    for (y, row) in inner.rows().zip(ds.scroll..) {
        if row == selection.cursor {
            frame
                .buffer_mut()
                .set_style(y, Style::default().bg(theme.selection_cursor_bg));
        } else if selection.rows().contains(&row) {
            frame
                .buffer_mut()
                .set_style(y, Style::default().bg(theme.selection_bg));
        }
    }
}

pub fn render_right(app: &App, frame: &mut Frame, area: Rect) {
    let theme = &app.theme;
    let is_focused = app.active_panel == Panel::DiffView;
    let border_color = if app.is_selecting() {
        theme.yellow
    } else if is_focused {
        theme.cyan
    } else {
        theme.fg_dim
    };

    let title = match &app.diff_state {
        Some(_) if app.is_selecting() => format!(" Selected {} ", app.selection_label()),
        Some(ds) => {
            // A new or unchanged file is shown alone, so there is no before
            let side = if ds.is_one_sided() { "" } else { "After: " };
            let staged = if ds.source == DiffSource::Staged {
                " (staged)"
            } else {
                ""
            };
            let mode_info = if ds.hunks.is_empty() {
                String::new()
            } else {
                format!(" [hunk {}/{}]", ds.current_hunk + 1, ds.hunks.len())
            };
            format!(
                " {side}{}{staged}{mode_info} ",
                review::short_path(&ds.file_path)
            )
        }
        None => " After ".into(),
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border_color))
        .style(Style::default().bg(theme.bg));

    // Show large file warning instead of diff
    if let Some((ref path, size, _)) = app.large_file_skipped {
        let size_str = format_file_size(size);
        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  {path}"),
                Style::default().fg(theme.fg),
            )),
            Line::from(""),
            Line::from(Span::styled(
                format!("  File is too large to auto-diff ({size_str})"),
                Style::default().fg(theme.yellow),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "  Press Enter to load anyway",
                Style::default().fg(theme.fg_dim),
            )),
        ];
        frame.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    let Some(ds) = &app.diff_state else {
        frame.render_widget(Paragraph::new("").block(block), area);
        return;
    };

    let visible_height = area.height.saturating_sub(2) as usize;

    let lines: Vec<Line> = ds
        .right_lines
        .iter()
        .enumerate()
        .skip(ds.scroll)
        .take(visible_height)
        .map(|(i, dl)| {
            let highlight = get_line_highlight(ds, i, is_focused);

            let line_num = line_number(app, ds, i, dl);
            let (num_style, text_style) = line_styles(&dl.kind, &highlight, theme);

            let mut spans = vec![Span::styled(line_num, num_style)];
            let visible = skip_chars(&dl.content, ds.h_scroll);
            push_highlighted_content(app, visible, &dl.kind, text_style, &mut spans);
            Line::from(spans)
        })
        .collect();

    // Split area: main diff content + 1-col overview bar on the right
    let [main_area, bar_area] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(1)]).areas(area);

    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, main_area);
    highlight_selection(ds, theme, frame, main_area);
    label_names(app, ds, frame, main_area);

    super::overview_bar::render(
        frame,
        &ds.right_lines,
        ds.scroll,
        bar_area.height as usize,
        bar_area,
        theme,
    );
}

/// Put a letter on each name of the selected line, to choose one with.
fn label_names(app: &App, ds: &DiffState, frame: &mut Frame, panel: Rect) {
    let (Some(names), Some(selection)) = (&app.names, &ds.selection) else {
        return;
    };
    let row = selection.cursor;
    let line = &ds.right_lines[row];
    let inner = panel.inner(Margin::new(1, 1));
    let text_start = Span::raw(line_number(app, ds, row, line)).width();
    let style = Style::default()
        .fg(app.theme.black)
        .bg(app.theme.yellow)
        .add_modifier(Modifier::BOLD);
    for (name, label) in names.iter().zip(lsp::LABELS.chars()) {
        let before = line.source()[..name.start].replace('\t', "    ");
        if before.chars().count() < ds.h_scroll {
            continue;
        }
        let x = text_start + Span::raw(skip_chars(&before, ds.h_scroll)).width();
        let y = row.saturating_sub(ds.scroll);
        if x < inner.width as usize && y < inner.height as usize {
            frame.buffer_mut()[(inner.x + x as u16, inner.y + y as u16)]
                .set_char(label)
                .set_style(style);
        }
    }
}

/// The file's own line number, blank for a spacer, and a dot if there is a
/// review comment on the line.
fn line_number(app: &App, ds: &DiffState, row: usize, dl: &DiffLine) -> String {
    let Some(n) = dl.line_no else {
        return " ".repeat(5);
    };
    let is_left = std::ptr::eq(dl, &ds.left_lines[row]);
    let commented = app
        .comments
        .iter()
        .any(|c| c.removed == is_left && c.covers(ds, row));
    format!("{n:>4}{}", if commented { '●' } else { ' ' })
}

#[derive(PartialEq, Eq)]
enum LineHighlight {
    None,
    CurrentHunk,
    Selected,
}

fn get_line_highlight(ds: &DiffState, display_row: usize, is_focused: bool) -> LineHighlight {
    if !is_focused {
        return LineHighlight::None;
    }
    if let Some(selection) = &ds.selection {
        return if selection.rows().contains(&display_row) {
            LineHighlight::Selected
        } else {
            LineHighlight::None
        };
    }
    match ds.hunks.get(ds.current_hunk) {
        Some(hunk)
            if display_row >= hunk.display_start
                && display_row < hunk.display_end
                && ds.left_lines[display_row].hunk_index.is_some() =>
        {
            LineHighlight::CurrentHunk
        }
        _ => LineHighlight::None,
    }
}

/// Push syntax-highlighted spans for a line's content, falling back to a single styled span.
/// Return the substring after skipping `n` characters (char-aware).
fn skip_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return s;
    }
    let byte_offset = s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len());
    &s[byte_offset..]
}

fn push_highlighted_content<'a>(
    app: &App,
    content: &'a str,
    kind: &DiffLineKind,
    fallback_style: Style,
    spans: &mut Vec<Span<'a>>,
) {
    // Don't highlight spacer lines or empty content
    if *kind == DiffLineKind::Spacer || content.is_empty() {
        spans.push(Span::styled(content, fallback_style));
        return;
    }

    // Try syntax highlighting based on file extension
    if let Some(ds) = &app.diff_state {
        if let Some(ext) = syntax::file_extension(&ds.file_path) {
            let bg = fallback_style.bg.unwrap_or(app.theme.bg);
            if let Some(highlighted) = app.highlighter.highlight_line(content, ext, bg) {
                spans.extend(highlighted);
                return;
            }
        }
    }

    spans.push(Span::styled(content, fallback_style));
}

fn truncate_str(s: &str, max_len: usize) -> String {
    let chars: Vec<char> = s.chars().take(max_len).collect();
    let truncated: String = chars.iter().collect();
    if chars.len() < max_len {
        format!("{truncated}{}", " ".repeat(max_len - chars.len()))
    } else {
        truncated
    }
}

fn line_styles(kind: &DiffLineKind, highlight: &LineHighlight, theme: &Theme) -> (Style, Style) {
    let (bg, change_bg_boost) = match highlight {
        LineHighlight::Selected => {
            let style = Style::default().bg(theme.selection_bg);
            let fg = match kind {
                DiffLineKind::Removed => theme.red,
                DiffLineKind::Added => theme.green,
                DiffLineKind::Equal | DiffLineKind::Spacer => theme.fg,
            };
            return (
                style.fg(theme.yellow).add_modifier(Modifier::BOLD),
                style.fg(fg),
            );
        }
        LineHighlight::CurrentHunk => (theme.diff_hunk_bg, true),
        LineHighlight::None => (theme.bg, false),
    };

    match kind {
        DiffLineKind::Equal => (
            Style::default().fg(theme.fg_dim).bg(bg),
            Style::default().fg(theme.fg).bg(bg),
        ),
        DiffLineKind::Removed => (
            Style::default().fg(theme.fg_dim).bg(bg),
            Style::default().fg(theme.red).bg(if change_bg_boost {
                theme.diff_removed_bg_bright
            } else {
                theme.diff_removed_bg
            }),
        ),
        DiffLineKind::Added => (
            Style::default().fg(theme.fg_dim).bg(bg),
            Style::default().fg(theme.green).bg(if change_bg_boost {
                theme.diff_added_bg_bright
            } else {
                theme.diff_added_bg
            }),
        ),
        DiffLineKind::Spacer => (
            Style::default().fg(theme.fg_dim).bg(bg),
            Style::default().fg(theme.fg_dim).bg(bg),
        ),
    }
}

fn format_file_size(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}
