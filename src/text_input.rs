use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

pub struct TextInput {
    pub lines: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
}

impl TextInput {
    pub fn new(initial: &str) -> Self {
        let lines: Vec<String> = if initial.is_empty() {
            vec![String::new()]
        } else {
            initial.lines().map(String::from).collect()
        };
        let cursor_row = lines.len().saturating_sub(1);
        let cursor_col = lines.last().map_or(0, |l| l.chars().count());
        Self {
            lines,
            cursor_row,
            cursor_col,
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        let line = &mut self.lines[self.cursor_row];
        let byte_idx = char_to_byte_idx(line, self.cursor_col);
        line.insert(byte_idx, ch);
        self.cursor_col += 1;
    }

    pub fn insert_newline(&mut self) {
        let line = &mut self.lines[self.cursor_row];
        let byte_idx = char_to_byte_idx(line, self.cursor_col);
        let rest = line[byte_idx..].to_string();
        line.truncate(byte_idx);
        self.cursor_row += 1;
        self.cursor_col = 0;
        self.lines.insert(self.cursor_row, rest);
    }

    pub fn backspace(&mut self) {
        if self.cursor_col > 0 {
            let line = &mut self.lines[self.cursor_row];
            let byte_idx = char_to_byte_idx(line, self.cursor_col - 1);
            let end_idx = char_to_byte_idx(line, self.cursor_col);
            line.replace_range(byte_idx..end_idx, "");
            self.cursor_col -= 1;
        } else if self.cursor_row > 0 {
            let removed = self.lines.remove(self.cursor_row);
            self.cursor_row -= 1;
            self.cursor_col = self.lines[self.cursor_row].chars().count();
            self.lines[self.cursor_row].push_str(&removed);
        }
    }

    pub fn move_left(&mut self) {
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        }
    }

    pub fn move_right(&mut self) {
        let len = self.lines[self.cursor_row].chars().count();
        if self.cursor_col < len {
            self.cursor_col += 1;
        }
    }

    pub fn move_up(&mut self) {
        if self.cursor_row > 0 {
            self.cursor_row -= 1;
            let len = self.lines[self.cursor_row].chars().count();
            self.cursor_col = self.cursor_col.min(len);
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor_row < self.lines.len() - 1 {
            self.cursor_row += 1;
            let len = self.lines[self.cursor_row].chars().count();
            self.cursor_col = self.cursor_col.min(len);
        }
    }

    pub fn move_home(&mut self) {
        self.cursor_col = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor_col = self.lines[self.cursor_row].chars().count();
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }
}

impl std::fmt::Display for TextInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.lines.join("\n"))
    }
}

/// Type, paste, or delete at the end of a query. False if the event is
/// something else.
pub fn edit_query(query: &mut String, event: &Event) -> bool {
    match event {
        // Not the line break after a copied path
        Event::Paste(text) => query.extend(text.chars().filter(|c| !c.is_control())),
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            let alt = key.modifiers.contains(KeyModifiers::ALT);
            match key.code {
                KeyCode::Backspace => {
                    query.pop();
                }
                // AltGr characters arrive as Ctrl+Alt on some terminals
                KeyCode::Char(ch) if ctrl == alt => query.push(ch),
                _ => return false,
            }
        }
        _ => return false,
    }
    true
}

pub fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_empty_string_has_one_empty_line() {
        let t = TextInput::new("");
        assert_eq!(t.lines, vec![String::new()]);
        assert_eq!(t.cursor_row, 0);
        assert_eq!(t.cursor_col, 0);
    }

    #[test]
    fn test_new_multiline_starts_at_end() {
        let t = TextInput::new("first\nsecond");
        assert_eq!(t.lines, vec!["first".to_string(), "second".to_string()]);
        assert_eq!(t.cursor_row, 1);
        assert_eq!(t.cursor_col, 6);
    }

    #[test]
    fn test_backspace_at_origin_is_a_noop() {
        let mut t = TextInput::new("");
        t.backspace();
        assert_eq!(t.lines, vec![String::new()]);
        assert_eq!(t.cursor_row, 0);
        assert_eq!(t.cursor_col, 0);
    }

    #[test]
    fn test_backspace_at_column_zero_joins_with_previous_line() {
        let mut t = TextInput::new("first\nsecond");
        t.cursor_row = 1;
        t.cursor_col = 0;
        t.backspace();
        assert_eq!(t.lines, vec!["firstsecond".to_string()]);
        assert_eq!(t.cursor_row, 0);
        assert_eq!(t.cursor_col, 5);
    }

    #[test]
    fn test_backspace_multibyte_char_preserves_utf8_boundaries() {
        // 'é' is 2 bytes, '🦀' is 4 bytes; cursor_col is char-indexed.
        let mut t = TextInput::new("");
        t.insert_char('é');
        t.insert_char('🦀');
        assert_eq!(t.lines[0], "é🦀");
        assert_eq!(t.cursor_col, 2);
        t.backspace();
        assert_eq!(t.lines[0], "é");
        assert_eq!(t.cursor_col, 1);
        t.backspace();
        assert_eq!(t.lines[0], "");
        assert_eq!(t.cursor_col, 0);
    }

    #[test]
    fn test_insert_newline_splits_line() {
        let mut t = TextInput::new("helloworld");
        t.cursor_col = 5;
        t.insert_newline();
        assert_eq!(t.lines, vec!["hello".to_string(), "world".to_string()]);
        assert_eq!(t.cursor_row, 1);
        assert_eq!(t.cursor_col, 0);
    }

    #[test]
    fn test_move_left_and_right_clamp_at_edges() {
        let mut t = TextInput::new("abc");
        t.cursor_col = 0;
        t.move_left();
        assert_eq!(t.cursor_col, 0);
        t.cursor_col = 3;
        t.move_right();
        assert_eq!(t.cursor_col, 3);
    }

    #[test]
    fn test_move_up_from_first_row_is_a_noop() {
        let mut t = TextInput::new("only");
        t.move_up();
        assert_eq!(t.cursor_row, 0);
    }

    #[test]
    fn test_move_down_from_last_row_is_a_noop() {
        let mut t = TextInput::new("only");
        t.move_down();
        assert_eq!(t.cursor_row, 0);
    }

    #[test]
    fn test_move_up_clamps_cursor_col_to_shorter_line() {
        let mut t = TextInput::new("short\nmuch longer line");
        t.cursor_row = 1;
        t.cursor_col = 15;
        t.move_up();
        assert_eq!(t.cursor_row, 0);
        assert_eq!(t.cursor_col, 5);
    }

    #[test]
    fn test_is_empty_treats_whitespace_as_empty() {
        let t = TextInput::new("   \n\t  ");
        assert!(t.is_empty());
    }

    #[test]
    fn test_is_empty_false_for_real_content() {
        let t = TextInput::new("hello");
        assert!(!t.is_empty());
    }

    #[test]
    fn test_display_joins_lines_with_newlines() {
        let t = TextInput::new("a\nb\nc");
        assert_eq!(t.to_string(), "a\nb\nc");
    }

    #[test]
    fn test_char_to_byte_idx_past_end_returns_string_len() {
        assert_eq!(char_to_byte_idx("abc", 5), 3);
        assert_eq!(char_to_byte_idx("é", 5), 2);
    }

    #[test]
    fn test_char_to_byte_idx_for_multibyte_chars() {
        // "é🦀b" — 2 + 4 + 1 = 7 bytes, 3 chars
        let s = "é🦀b";
        assert_eq!(char_to_byte_idx(s, 0), 0);
        assert_eq!(char_to_byte_idx(s, 1), 2);
        assert_eq!(char_to_byte_idx(s, 2), 6);
    }
}
