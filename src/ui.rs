mod diff_view;
mod file_panel;
mod overview_bar;
mod popup;
mod status_bar;

use crate::app::{App, DiffState};
use crate::theme::Theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState};
use ratatui::Frame;

/// Centred popup rect, sized as a percentage of the parent area.
/// Used by overlay renderers in `ui::popup` and `crate::overlays::*`.
pub(crate) fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let [_, v_center, _] = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .areas(area);

    let [_, h_center, _] = Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .areas(v_center);

    h_center
}

/// Draw the list of a popup, scrolled to the selected row.
pub(crate) fn render_list(
    items: Vec<ListItem>,
    block: Block,
    selected: usize,
    theme: &Theme,
    frame: &mut Frame,
    area: Rect,
) {
    let selected_style = Style::default()
        .bg(theme.selection_bg)
        .add_modifier(Modifier::BOLD);
    let list = List::new(items)
        .block(block)
        .highlight_style(selected_style);
    let mut state = ListState::default().with_selected(Some(selected));
    frame.render_stateful_widget(list, area, &mut state);
}

pub fn render(app: &App, frame: &mut Frame) {
    // Clear entire frame to avoid stale overlay artifacts
    frame.render_widget(Clear, frame.area());
    // Fill background with theme color
    frame.render_widget(
        Block::default().style(Style::default().bg(app.theme.bg)),
        frame.area(),
    );
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    let [file_area, diff_area] =
        Layout::horizontal([Constraint::Length(30), Constraint::Fill(1)]).areas(body);

    status_bar::render_header(app, frame, header);
    file_panel::render(app, frame, file_area);

    if !app.show_blame && app.diff_state.as_ref().is_some_and(DiffState::is_one_sided) {
        // The left side has nothing to add (but blame is drawn there)
        diff_view::render_right(app, frame, diff_area);
    } else {
        let [diff_left, diff_right] =
            Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(diff_area);
        diff_view::render_left(app, frame, diff_left);
        diff_view::render_right(app, frame, diff_right);
    }

    status_bar::render_footer(app, frame, footer);

    // Render overlay on top
    popup::render(app, frame);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Message;
    use crate::git::test_helpers::TestRepo;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_new_and_unchanged_files_use_the_full_width() {
        let tr = TestRepo::with_initial_commit();
        tr.write_file("new.txt", "brand new\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        let has_left_panel = |app: &App| {
            let mut terminal = Terminal::new(TestBackend::new(110, 12)).unwrap();
            terminal.draw(|frame| render(app, frame)).unwrap();
            format!("{}", terminal.backend()).contains(" Before ")
        };
        assert!(!has_left_panel(&app), "new file");

        tr.add_and_commit("new.txt", "brand new\n", "commit it");
        app.opened_file = Some("new.txt".into());
        app.update(Message::AutoRefresh).unwrap();
        assert!(!has_left_panel(&app), "unchanged file");

        tr.write_file("new.txt", "edited\n");
        app.update(Message::AutoRefresh).unwrap();
        assert!(has_left_panel(&app), "edited file");
    }

    #[test]
    fn test_selected_rows_are_coloured_across_both_panels() {
        let tr = TestRepo::with_initial_commit();
        tr.add_and_commit("a.txt", "one\nold\n", "add a");
        tr.write_file("a.txt", "one\n\nnew\n");
        let mut app = App::new(&tr.path_str()).unwrap();
        // Rows: one, -old, + (blank), +new
        for msg in [Message::SwitchPanel, Message::MoveUp, Message::ExtendDown] {
            app.update(msg).unwrap();
        }

        let mut terminal = Terminal::new(TestBackend::new(110, 12)).unwrap();
        terminal.draw(|frame| render(&app, frame)).unwrap();
        let buffer = terminal.backend().buffer();

        let (range, cursor) = (app.theme.selection_bg, app.theme.selection_cursor_bg);
        // Last text column of each panel, where no line has any text
        for x in [68, 107] {
            let colours: Vec<_> = (2..6).map(|y| buffer[(x, y)].bg).collect();
            assert_eq!(colours[1..3], [range, cursor], "column {x}");
            assert!(colours[0] != range && colours[3] != range, "column {x}");
        }
        let footer: String = (0..110).map(|x| buffer[(x, 11)].symbol()).collect();
        assert!(
            footer.starts_with(" SELECT  a.txt:2 (2 lines) "),
            "{footer}"
        );
    }
}
