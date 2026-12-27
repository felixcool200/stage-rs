use ratatui::style::{Color, Style};
use ratatui::text::Span;
use std::cell::RefCell;
use std::collections::HashMap;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Style as SynStyle, ThemeSet};
use syntect::parsing::SyntaxSet;

/// Far more lines than fit on a screen, but not enough to matter for memory.
const MAX_CACHED_LINES: usize = 10_000;

/// Length in bytes and colour of each part of a line.
type LineColors = Vec<(usize, Color)>;

pub struct Highlighter {
    syntax_set: SyntaxSet,
    theme: syntect::highlighting::Theme,
    /// Finding the colours is slow and every key press redraws the screen, so
    /// they are kept per extension and line. None = no syntax for the extension.
    cache: RefCell<HashMap<String, Option<LineColors>>>,
}

impl Highlighter {
    pub fn new(theme_name: &str) -> Self {
        let syntax_set = SyntaxSet::load_defaults_newlines();
        let theme_set = ThemeSet::load_defaults();
        let theme = theme_set
            .themes
            .get(theme_name)
            .unwrap_or(&theme_set.themes["base16-eighties.dark"])
            .clone();
        Highlighter {
            syntax_set,
            theme,
            cache: RefCell::default(),
        }
    }

    /// Highlight a line of code, returning styled spans.
    /// `bg` is the background color from the diff context (hunk/line highlight).
    /// Returns None if no syntax is found for the extension.
    pub fn highlight_line<'a>(
        &self,
        content: &'a str,
        extension: &str,
        bg: Color,
    ) -> Option<Vec<Span<'a>>> {
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= MAX_CACHED_LINES {
            cache.clear();
        }
        let colors = cache
            .entry(format!("{extension}\n{content}"))
            .or_insert_with(|| self.line_colors(content, extension))
            .as_ref()?;

        let mut rest = content;
        let spans = colors.iter().map(|&(len, fg)| {
            let (text, tail) = rest.split_at(len);
            rest = tail;
            Span::styled(text, Style::default().fg(fg).bg(bg))
        });
        Some(spans.collect())
    }

    fn line_colors(&self, content: &str, extension: &str) -> Option<LineColors> {
        let syntax = self.syntax_set.find_syntax_by_extension(extension)?;
        let mut h = HighlightLines::new(syntax, &self.theme);
        let regions = h.highlight_line(content, &self.syntax_set).ok()?;
        let theme_bg = self.theme.settings.background;
        let theme_fg = self.theme.settings.foreground;
        let colors = regions.into_iter().map(|(style, text)| {
            let fg = syn_color_to_ratatui_checked(style, theme_bg, theme_fg);
            (text.len(), fg)
        });
        Some(colors.collect())
    }
}

/// Convert syntect foreground color to ratatui, substituting the theme's default
/// foreground when the color is too close to the theme background (which would
/// make text invisible). Some syntect themes assign their background color as
/// the foreground for certain tokens (e.g. `)` in JavaScript with base16-eighties.dark).
fn syn_color_to_ratatui_checked(
    style: SynStyle,
    theme_bg: Option<syntect::highlighting::Color>,
    theme_fg: Option<syntect::highlighting::Color>,
) -> Color {
    let c = style.foreground;
    if let Some(bg) = theme_bg {
        let dist_sq = (c.r as i32 - bg.r as i32).pow(2)
            + (c.g as i32 - bg.g as i32).pow(2)
            + (c.b as i32 - bg.b as i32).pow(2);
        if dist_sq < 400 {
            // Too close to background — use theme default foreground
            return theme_fg
                .map(|fc| Color::Rgb(fc.r, fc.g, fc.b))
                .unwrap_or(Color::White);
        }
    }
    Color::Rgb(c.r, c.g, c.b)
}

/// Extract the file extension from a path.
pub fn file_extension(path: &str) -> Option<&str> {
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_drawing_a_line_again_only_changes_the_background() {
        let highlighter = Highlighter::new("base16-eighties.dark");
        let line = "let å = \"ö\"; // done";
        let draw = |ext, bg| highlighter.highlight_line(line, ext, bg);
        let first = draw("rs", Color::Black).unwrap();
        let again = draw("rs", Color::Red).unwrap();

        assert!(first.len() > 3, "{first:?}");
        assert_eq!(first.iter().map(|s| &*s.content).collect::<String>(), line);
        for (a, b) in first.iter().zip(&again) {
            assert_eq!((&a.content, a.style.fg), (&b.content, b.style.fg));
            assert_eq!(b.style.bg, Some(Color::Red));
        }
        // The same text in another language is another line
        assert_ne!(draw("py", Color::Black).unwrap(), first);
        assert!(draw("nope", Color::Black).is_none());
    }

    #[test]
    fn test_file_extension_rs() {
        assert_eq!(file_extension("src/main.rs"), Some("rs"));
    }

    #[test]
    fn test_file_extension_nested_path() {
        assert_eq!(file_extension("src/git/diff.rs"), Some("rs"));
    }

    #[test]
    fn test_file_extension_no_ext() {
        assert_eq!(file_extension("Makefile"), None);
    }

    #[test]
    fn test_file_extension_hidden_file() {
        assert_eq!(file_extension(".gitignore"), None);
    }

    #[test]
    fn test_file_extension_dotfile_with_ext() {
        assert_eq!(file_extension(".config.toml"), Some("toml"));
    }

    #[test]
    fn test_file_extension_multiple_dots() {
        assert_eq!(file_extension("archive.tar.gz"), Some("gz"));
    }

    #[test]
    fn test_file_extension_js() {
        assert_eq!(file_extension("index.js"), Some("js"));
    }
}
