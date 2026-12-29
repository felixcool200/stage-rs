use crate::app::{App, Message, Overlay};
use crate::keymap::{self, InputContext};
use color_eyre::Result;
use crossterm::event::{self, Event};
use std::time::Duration;

const AUTO_REFRESH_SECS: u64 = 2;

pub fn poll_event(app: &App) -> Result<Option<Message>> {
    // Don't auto-refresh while an overlay is open or lines are being selected
    let is_paused = app.overlay.is_active() || app.is_selecting();
    let interval = Duration::from_secs(AUTO_REFRESH_SECS);
    let remaining = interval.saturating_sub(app.last_refresh.elapsed());
    if remaining.is_zero() && !is_paused {
        return Ok(Some(Message::AutoRefresh));
    }

    let longest = Duration::from_millis(250);
    let timeout = if is_paused {
        longest
    } else {
        remaining.min(longest)
    };

    if !event::poll(timeout)? {
        return Ok(None);
    }

    let Event::Key(key) = event::read()? else {
        return Ok(None);
    };

    if key.kind != crossterm::event::KeyEventKind::Press {
        return Ok(None);
    }

    // Route to overlay handlers when active
    if app.overlay.is_active() {
        let ctx = match &app.overlay {
            Overlay::GitLog { .. } => InputContext::GitLog,
            Overlay::CommentList { .. } => InputContext::CommentList,
            Overlay::PromptHistory(_) => InputContext::PromptHistory,
            Overlay::References(_) => InputContext::References,
            Overlay::Hover(_) => InputContext::Hover,
            // Reads raw input, see App::handle_text_event
            Overlay::FilePicker(_) | Overlay::Search(_) => return Ok(None),
            Overlay::None => unreachable!(),
        };
        return Ok(keymap::resolve(ctx, key));
    }

    Ok(keymap::resolve(app.panel_context(), key))
}
