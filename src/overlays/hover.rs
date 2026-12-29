use crate::keymap::{self, InputContext};
use crate::markdown::{self, TextLine};
use crate::syntax::Highlighter;
use crate::theme::Theme;
use crate::ui::rect_away_from;
use ratatui::layout::Size;
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

/// What a language server tells about a name: its type and documentation.
pub struct HoverState {
    name: String,
    lines: Vec<TextLine>,
    /// The first row that is shown
    pub scroll: usize,
}

impl HoverState {
    pub fn new(name: String, markdown: &str) -> Self {
        Self {
            name,
            lines: markdown::read(markdown),
            scroll: 0,
        }
    }

    /// The height of the box, and how far its text can be scrolled.
    pub fn layout(&self, screen: Size) -> (u16, usize) {
        let lines = self.lines.iter().map(|line| Line::raw(&line.text));
        let rows = paragraph(lines.collect()).line_count(screen.width.saturating_sub(2));
        // With more, a line in the middle of the screen would be covered
        let most = usize::from(screen.height.saturating_sub(2) / 2).saturating_sub(2);
        let shown = rows.min(most);
        (shown as u16 + 2, rows - shown)
    }
}

fn paragraph(lines: Vec<Line>) -> Paragraph {
    Paragraph::new(lines).wrap(Wrap { trim: false })
}

/// Draw the text over the diff, away from the line it is about.
pub fn render(
    state: &HoverState,
    selection_row: u16,
    highlighter: &Highlighter,
    theme: &Theme,
    frame: &mut Frame,
) {
    let screen = frame.area();
    let (height, last_scroll) = state.layout(screen.as_size());
    let area = rect_away_from(selection_row, height, screen);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(format!(" {} ", state.name))
        .title_bottom(keymap::hint_line(InputContext::Hover, theme))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.cyan))
        .style(Style::default().bg(theme.bg).fg(theme.fg));
    let lines = state.lines.iter().map(|line| {
        let language = line.language.as_deref();
        let colored = language.and_then(|l| highlighter.highlight_line(&line.text, l, theme.bg));
        colored.map_or(Line::raw(&line.text), Line::from)
    });
    let scroll = state.scroll.min(last_scroll) as u16;
    let text = paragraph(lines.collect()).block(block).scroll((scroll, 0));
    frame.render_widget(text, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;
    use ratatui::Terminal;
    use std::collections::HashSet;

    #[test]
    fn test_long_text_scrolls_to_its_end() {
        let docs: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        let text = format!("\nfn f()\n\n\n{} {}\n", "wide".repeat(10), docs.join("\n"));
        let mut hover = HoverState::new("f".into(), &text);
        let mut shown = |scroll| {
            hover.scroll = scroll;
            let mut terminal = Terminal::new(TestBackend::new(30, 20)).unwrap();
            let theme = Theme::default_theme();
            let draw = |f: &mut Frame| render(&hover, 2, &Highlighter::new(), &theme, f);
            terminal.draw(draw).unwrap();
            let screen = terminal.backend().to_string();
            let rows = screen.lines().filter(|l| l.contains('│'));
            let rows = rows.map(|l| l.trim_matches(['"', '│']).trim().to_string());
            rows.collect::<Vec<_>>()
        };
        let first = shown(0);
        assert_eq!(first.len(), 7, "half of the screen, with the borders");
        assert_eq!(first[..2], ["fn f()", ""]);
        assert!(first[2].starts_with("wide"), "one empty line: {first:?}");

        let (_, last) = HoverState::new("f".into(), &text).layout(Size::new(30, 20));
        assert_eq!(shown(last)[6], "line 20");
        // The terminal can have become larger since
        assert_eq!(shown(last + 5), shown(last));
        assert_eq!(
            HoverState::new("x".into(), "int").layout(Size::new(30, 20)),
            (3, 0)
        );
    }

    #[test]
    fn test_the_line_it_is_about_stays_in_view() {
        let hover = HoverState::new("f".into(), &"x\n".repeat(100));
        for height in 6..=60 {
            let screen = Rect::new(0, 0, 80, height);
            let (box_height, _) = hover.layout(screen.as_size());
            // Below the header and the border, and above the border and the footer
            for row in 2..height - 2 {
                let area = rect_away_from(row, box_height, screen);
                let covered = area.y..area.bottom();
                assert!(!covered.contains(&row), "row {row} of {height}");
            }
        }
    }

    #[test]
    fn test_only_code_has_colors() {
        let markdown = "```rust\nfn f() -> u32\n```\n\nfn is a word\n\n```\nfn f()\n```";
        let hover = HoverState::new("f".into(), markdown);
        let theme = Theme::default_theme();
        let mut terminal = Terminal::new(TestBackend::new(30, 20)).unwrap();
        let draw = |f: &mut Frame| render(&hover, 2, &Highlighter::new(), &theme, f);
        terminal.draw(draw).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |text: &str| {
            let text = format!("│{text}");
            let row = |y| (0..30).map(|x| buffer[(x, y)].symbol()).collect::<String>();
            (0..20).find(|&y| row(y).starts_with(&text)).unwrap()
        };
        let colors = |y| (1..14).map(|x| buffer[(x, y)].fg).collect::<HashSet<_>>();
        assert!(colors(row("fn f() -> u32")).len() > 2);
        assert_eq!(colors(row("fn is a word")), HashSet::from([theme.fg]));
        assert_eq!(colors(row("fn f()  ")), HashSet::from([theme.fg]));
    }
}
