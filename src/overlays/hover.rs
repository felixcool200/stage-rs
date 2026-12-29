use crate::keymap::{self, InputContext};
use crate::theme::Theme;
use crate::ui::rect_away_from;
use ratatui::layout::Size;
use ratatui::style::Style;
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

/// What a language server tells about a name: its type and documentation.
pub struct HoverState {
    name: String,
    text: String,
    /// The first row that is shown
    pub scroll: usize,
}

impl HoverState {
    pub fn new(name: String, text: &str) -> Self {
        let text = text.replace('\t', "    ");
        let mut lines: Vec<&str> = text.trim().lines().map(str::trim_end).collect();
        // rust-analyzer puts several empty lines between the parts
        lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
        Self {
            name,
            text: lines.join("\n"),
            scroll: 0,
        }
    }

    fn paragraph(&self) -> Paragraph<'_> {
        Paragraph::new(self.text.as_str()).wrap(Wrap { trim: false })
    }

    /// The height of the box, and how far its text can be scrolled.
    pub fn layout(&self, screen: Size) -> (u16, usize) {
        let rows = self.paragraph().line_count(screen.width.saturating_sub(2));
        let most = usize::from(screen.height / 2).saturating_sub(2);
        let shown = rows.min(most);
        (shown as u16 + 2, rows - shown)
    }
}

/// Draw the text over the diff, away from the line it is about.
pub fn render(state: &HoverState, selection_row: u16, theme: &Theme, frame: &mut Frame) {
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
    let scroll = state.scroll.min(last_scroll) as u16;
    frame.render_widget(state.paragraph().block(block).scroll((scroll, 0)), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_long_text_scrolls_to_its_end() {
        let docs: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        let text = format!("\nfn f()\n\n\n{} {}\n", "wide".repeat(10), docs.join("\n"));
        let mut hover = HoverState::new("f".into(), &text);
        let mut shown = |scroll| {
            hover.scroll = scroll;
            let mut terminal = Terminal::new(TestBackend::new(30, 20)).unwrap();
            let theme = Theme::default_theme();
            terminal.draw(|f| render(&hover, 2, &theme, f)).unwrap();
            let screen = terminal.backend().to_string();
            let rows = screen.lines().filter(|l| l.contains('│'));
            let rows = rows.map(|l| l.trim_matches(['"', '│']).trim().to_string());
            rows.collect::<Vec<_>>()
        };
        let first = shown(0);
        assert_eq!(first.len(), 8, "half of the screen, with the borders");
        assert_eq!(first[..2], ["fn f()", ""]);
        assert!(first[2].starts_with("wide"), "one empty line: {first:?}");

        let (_, last) = HoverState::new("f".into(), &text).layout(Size::new(30, 20));
        assert_eq!(shown(last)[7], "line 20");
        // The terminal can have become larger since
        assert_eq!(shown(last + 5), shown(last));
        assert_eq!(
            HoverState::new("x".into(), "int").layout(Size::new(30, 20)),
            (3, 0)
        );
    }
}
