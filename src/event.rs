use crate::app::{App, Message, Overlay};
use crate::keymap::{self, InputContext};
use color_eyre::Result;
use crossterm::event::{self, Event};
use std::time::Duration;

const AUTO_REFRESH_SECS: u64 = 2;

pub fn poll_event(app: &App) -> Result<Option<Message>> {
    // Don't auto-refresh while an overlay is open or lines are being selected
    if !app.overlay.is_active()
        && !app.is_selecting()
        && app.last_refresh.elapsed() >= Duration::from_secs(AUTO_REFRESH_SECS)
    {
        return Ok(Some(Message::AutoRefresh));
    }

    let remaining =
        Duration::from_secs(AUTO_REFRESH_SECS).saturating_sub(app.last_refresh.elapsed());
    let timeout = remaining.min(Duration::from_millis(250));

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
            Overlay::StashList { .. } => InputContext::StashList,
            Overlay::WorktreeList { .. } => InputContext::WorktreeList,
            Overlay::BranchList { .. } => InputContext::BranchList,
            Overlay::CommitDetail { .. } => InputContext::CommitDetail,
            Overlay::CommentList { .. } => InputContext::CommentList,
            Overlay::PromptHistory(_) => InputContext::PromptHistory,
            // Reads raw input, see App::handle_text_event
            Overlay::FilePicker(_) => return Ok(None),
            Overlay::None => unreachable!(),
        };
        return Ok(keymap::resolve(ctx, key));
    }

    Ok(keymap::resolve(app.panel_context(), key))
}
