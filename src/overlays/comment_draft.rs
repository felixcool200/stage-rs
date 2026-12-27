use crate::review::Comment;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

const HEIGHT: u16 = 8;

/// A comment being written.
pub struct CommentDraft {
    pub comment: Comment,
    pub input: TextInput,
    /// The saved comment this draft is an edit of
    pub replaces: Option<Comment>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DraftAction {
    Continue,
    Save,
    Cancel,
}

impl CommentDraft {
    pub fn new(comment: Comment) -> Self {
        Self {
            comment,
            input: TextInput::new(""),
            replaces: None,
        }
    }

    pub fn edit(comment: Comment) -> Self {
        Self {
            input: TextInput::new(&comment.text),
            replaces: Some(comment.clone()),
            comment,
        }
    }

    pub fn handle_event(&mut self, event: &Event) -> DraftAction {
        let key = match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => key,
            Event::Paste(text) => {
                self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                return DraftAction::Continue;
            }
            _ => return DraftAction::Continue,
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => return DraftAction::Cancel,
            KeyCode::Char('c') if ctrl => return DraftAction::Cancel,
            KeyCode::Enter if alt => self.input.insert_newline(),
            KeyCode::Char('j') if ctrl => self.input.insert_newline(),
            KeyCode::Enter if !self.input.is_empty() => return DraftAction::Save,
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Left => self.input.move_left(),
            KeyCode::Right => self.input.move_right(),
            KeyCode::Up => self.input.move_up(),
            KeyCode::Down => self.input.move_down(),
            KeyCode::Home => self.input.move_home(),
            KeyCode::End => self.input.move_end(),
            // AltGr characters arrive as Ctrl+Alt on some terminals
            KeyCode::Char(ch) if ctrl == alt => self.input.insert_char(ch),
            _ => {}
        }
        DraftAction::Continue
    }

    fn insert(&mut self, text: &str) {
        for ch in text.chars() {
            match ch {
                '\n' => self.input.insert_newline(),
                ch => self.input.insert_char(ch),
            }
        }
    }
}

/// Break the text into rows of `width` characters. Also returns the cursor's
/// row and column among them.
fn wrap(input: &TextInput, width: usize) -> (Vec<String>, usize, usize) {
    let mut rows = Vec::new();
    let mut cursor = (0, 0);
    for (i, line) in input.lines.iter().enumerate() {
        let first = rows.len();
        let chars: Vec<char> = line.chars().collect();
        rows.extend(chars.chunks(width).map(|c| c.iter().collect::<String>()));
        if i == input.cursor_row {
            cursor = (first + input.cursor_col / width, input.cursor_col % width);
        }
        // An empty line, or a cursor just past a full row, needs a row of its own
        if rows.len() == first || (i == input.cursor_row && cursor.0 == rows.len()) {
            rows.push(String::new());
        }
    }
    (rows, cursor.0, cursor.1)
}

/// Draw the text box over the diff, away from the selected lines.
/// `selection_row` is the screen row of the last selected line.
pub fn render(draft: &CommentDraft, selection_row: u16, theme: &Theme, frame: &mut Frame) {
    let screen = frame.area();
    let height = HEIGHT.min(screen.height);
    let bottom = screen.height.saturating_sub(height + 1); // +1 for the footer
    let area = Rect {
        y: if selection_row >= bottom { 1 } else { bottom },
        height,
        ..screen
    }
    .intersection(screen);
    frame.render_widget(Clear, area);

    let block = Block::default()
        .title(format!(" Comment on {} ", draft.comment.label()))
        .title_bottom(" Enter:save  Alt+Enter:new line  Esc:cancel ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.yellow))
        .style(Style::default().bg(theme.bg).fg(theme.fg));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }

    let (rows, row, col) = wrap(&draft.input, inner.width as usize);
    let scroll = (row + 1).saturating_sub(inner.height as usize);
    let lines: Vec<Line> = rows.into_iter().skip(scroll).map(Line::from).collect();
    frame.render_widget(Paragraph::new(lines), inner);
    frame.set_cursor_position(Position::new(
        inner.x + col as u16,
        inner.y + (row - scroll) as u16,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn draft(text: &str) -> CommentDraft {
        CommentDraft::edit(Comment {
            path: "a.rs".into(),
            commit: None,
            start: 1,
            end: 1,
            removed: false,
            excerpt: vec!["+x".into()],
            text: text.into(),
        })
    }

    fn press(draft: &mut CommentDraft, code: KeyCode, modifiers: KeyModifiers) -> DraftAction {
        draft.handle_event(&Event::Key(KeyEvent::new(code, modifiers)))
    }

    #[test]
    fn test_enter_saves_only_when_there_is_text() {
        let mut d = draft("");
        let none = KeyModifiers::NONE;
        assert_eq!(press(&mut d, KeyCode::Enter, none), DraftAction::Continue);
        press(&mut d, KeyCode::Char('q'), none);
        press(&mut d, KeyCode::Enter, KeyModifiers::ALT);
        press(&mut d, KeyCode::Char('?'), KeyModifiers::SHIFT);
        assert_eq!(d.input.to_string(), "q\n?");
        assert_eq!(press(&mut d, KeyCode::Enter, none), DraftAction::Save);
        assert_eq!(press(&mut d, KeyCode::Esc, none), DraftAction::Cancel);
    }

    #[test]
    fn test_pasted_lines_do_not_save() {
        let mut d = draft("");
        let action = d.handle_event(&Event::Paste("one\r\ntwo\rq".into()));
        assert_eq!(action, DraftAction::Continue);
        assert_eq!(d.input.to_string(), "one\ntwo\nq");
    }

    #[test]
    fn test_wrap_places_the_cursor() {
        // (text, rows, cursor) with the cursor at the end of the text
        let cases = [
            ("", vec![""], (0, 0)),
            ("abc", vec!["abc"], (0, 3)),
            ("abcd", vec!["abcd", ""], (1, 0)),
            ("abcdef\n\nåä", vec!["abcd", "ef", "", "åä"], (3, 2)),
        ];
        for (text, rows, (row, col)) in cases {
            assert_eq!(
                wrap(&TextInput::new(text), 4),
                (rows.iter().map(|r| r.to_string()).collect(), row, col),
                "{text:?}"
            );
        }
    }
}
