use crate::git;
use crate::keymap::{self, InputContext};
use crate::overlays::picker;
use crate::review::short_path;
use crate::syntax::{file_extension, Highlighter};
use crate::theme::Theme;
use crate::ui::{centered_rect, render_list, visible_columns};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, ListItem, Paragraph};
use ratatui::Frame;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A line that uses a name, or has the text that was searched for.
pub struct Reference {
    pub path: String,
    pub line: usize,
    /// The function or type it is in, or empty
    pub scope: String,
    /// It is in one of the files under review
    pub changed: bool,
}

pub struct ReferencesState {
    pub title: String,
    /// None if these are the uses of a name
    pub search: Option<Search>,
    pub entries: Vec<Reference>,
    /// The lines of each file in `entries`, by path
    pub files: HashMap<String, Vec<String>>,
    pub selected: usize,
}

pub struct Search {
    pub query: String,
    /// The file to search in, or None for all files of the project
    pub only: Option<String>,
    pub files: Arc<Vec<PathBuf>>,
}

impl Search {
    pub fn title(&self) -> String {
        let place = self.only.as_deref().map(short_path);
        format!("Search in {}", place.as_deref().unwrap_or("files"))
    }
}

impl ReferencesState {
    pub fn uses(name: &str, entries: Vec<Reference>, root: &Path) -> Self {
        Self {
            title: format!(
                "{} uses of {name} (yellow: in a changed file)",
                entries.len()
            ),
            search: None,
            files: read_files(entries.iter().map(|r| r.path.as_str()), root),
            entries,
            selected: 0,
        }
    }

    pub fn search(only: Option<String>, files: Vec<PathBuf>) -> Self {
        let search = Search {
            query: String::new(),
            only,
            files: Arc::new(files),
        };
        Self {
            title: search.title(),
            search: Some(search),
            entries: Vec::new(),
            files: HashMap::new(),
            selected: 0,
        }
    }

    /// Read the files again, and move each use to where its code is now. The
    /// agent may have changed them since.
    pub fn update(&mut self, root: &Path) {
        for (path, lines) in &mut self.files {
            let now = read_lines(&root.join(path));
            if now == *lines {
                continue;
            }
            let follow = git::follow_lines(lines, &now);
            for entry in self.entries.iter_mut().filter(|r| r.path == *path) {
                entry.line = follow(entry.line - 1) + 1;
            }
            *lines = now;
        }
    }

    fn lines(&self, reference: &Reference) -> &[String] {
        self.files.get(&reference.path).map_or(&[], Vec::as_slice)
    }
}

/// The lines of files, by path.
pub fn read_files<'a>(
    paths: impl Iterator<Item = &'a str>,
    root: &Path,
) -> HashMap<String, Vec<String>> {
    let mut files = HashMap::new();
    for path in paths {
        if !files.contains_key(path) {
            files.insert(path.to_string(), read_lines(&root.join(path)));
        }
    }
    files
}

fn read_lines(file: &Path) -> Vec<String> {
    let text = git::read_text(file).unwrap_or_default();
    text.lines().map(|l| l.replace('\t', "    ")).collect()
}

/// Draw the lines, and the code around the selected one.
pub fn render(
    state: &ReferencesState,
    highlighter: &Highlighter,
    theme: &Theme,
    frame: &mut Frame,
) {
    let area = centered_rect(90, 80, frame.area());
    frame.render_widget(Clear, area);
    let [list_area, code_area] =
        Layout::vertical([Constraint::Percentage(50), Constraint::Fill(1)]).areas(area);

    let place = |r: &Reference| format!("{}:{}", short_path(&r.path), r.line);
    let places: Vec<String> = state.entries.iter().map(place).collect();
    let width = |text: &String| text.chars().count();
    let place_width = places.iter().map(width).max().unwrap_or(0);
    let scopes = state.entries.iter().map(|r| &r.scope);
    let scope_width = scopes.map(width).max().unwrap_or(0);
    let items: Vec<ListItem> = state
        .entries
        .iter()
        .zip(places)
        .map(|(reference, place)| {
            let color = if reference.changed {
                theme.yellow
            } else {
                theme.cyan
            };
            let text = state.lines(reference).get(reference.line - 1);
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!(" {place:<place_width$}  "),
                    Style::default().fg(color),
                ),
                Span::styled(
                    format!("{:<scope_width$}  ", reference.scope),
                    Style::default().fg(theme.fg),
                ),
                Span::styled(
                    text.map_or("", |t| visible_columns(t.trim(), 0, area.width)),
                    Style::default().fg(theme.fg_dim),
                ),
            ]))
        })
        .collect();

    let (block, list_area) = if let Some(search) = &state.search {
        let area = picker::render(&state.title, &search.query, theme, frame, list_area);
        (Block::new(), area)
    } else {
        let block = Block::default()
            .title(format!(" {} ", state.title))
            .title_bottom(keymap::hint_line(InputContext::References, theme))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.yellow))
            .style(Style::default().bg(theme.bg));
        (block, list_area)
    };
    render_list(items, block, state.selected, theme, frame, list_area);

    if let Some(reference) = state.entries.get(state.selected) {
        let lines = state.lines(reference);
        render_code(reference, lines, highlighter, theme, frame, code_area);
    }
}

fn render_code(
    reference: &Reference,
    lines: &[String],
    highlighter: &Highlighter,
    theme: &Theme,
    frame: &mut Frame,
    area: Rect,
) {
    let height = area.height.saturating_sub(2) as usize;
    // The use is in the middle, except near the ends of the file
    let first = (reference.line - 1)
        .saturating_sub(height / 2)
        .min(lines.len().saturating_sub(height));
    let extension = file_extension(&reference.path).unwrap_or_default();
    let code: Vec<Line> = lines
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(i, text)| {
            let text = visible_columns(text, 0, area.width);
            let bg = if i + 1 == reference.line {
                theme.selection_bg
            } else {
                theme.bg
            };
            let mut spans = vec![Span::styled(
                format!("{:>5} ", i + 1),
                Style::default().fg(theme.fg_dim),
            )];
            match highlighter.highlight_line(text, extension, bg) {
                Some(highlighted) => spans.extend(highlighted),
                None => spans.push(Span::raw(text)),
            }
            Line::from(spans).style(Style::default().fg(theme.fg).bg(bg))
        })
        .collect();
    let place = format!("{}:{}", short_path(&reference.path), reference.line);
    let title = format!(" {} ", format!("{place}  {}", reference.scope).trim_end());
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.fg_dim))
        .style(Style::default().bg(theme.bg));
    frame.render_widget(Paragraph::new(code).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_shows_the_scope_and_the_code_around_the_use() {
        let theme = Theme::default_theme();
        let highlighter = Highlighter::new();
        let entry = |line, scope: &str| Reference {
            path: "a.rs".into(),
            line,
            scope: scope.into(),
            changed: true,
        };
        let lines = (1..=50).map(|n| format!("call_{n}();")).collect();
        let mut state = ReferencesState {
            title: "3 uses of f".into(),
            search: None,
            entries: vec![entry(1, ""), entry(25, "impl A › run"), entry(50, "last")],
            files: HashMap::from([("a.rs".into(), lines)]),
            selected: 0,
        };
        // Of the 24 rows, the popup gets 80% and the code half of that
        let mut shown = |selected| {
            state.selected = selected;
            let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
            terminal
                .draw(|frame| render(&state, &highlighter, &theme, frame))
                .unwrap();
            let screen = terminal.backend().to_string();
            let numbers: Vec<usize> = screen
                .lines()
                .filter(|l| !l.contains("a.rs:"))
                .filter_map(|l| l.split_once("call_")?.1.split_once('(')?.0.parse().ok())
                .collect();
            (screen, numbers[0], *numbers.last().unwrap())
        };

        let (screen, first, last) = shown(1);
        assert!(
            screen.contains("a.rs:25  impl A › run  call_25();"),
            "{screen}"
        );
        assert!(first > 15 && first < 25 && last > 25 && last < 35);
        assert_eq!(shown(0).1, 1);
        assert_eq!(shown(2).2, 50);
    }
}
