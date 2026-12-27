use crate::app::{App, Message, Overlay, Panel};
use crate::keymap::{self, InputContext};
use color_eyre::Result;
use crossterm::event::{self, Event};
use std::time::Duration;

const AUTO_REFRESH_SECS: u64 = 2;

pub fn poll_event(app: &App) -> Result<Option<Message>> {
    // Don't auto-refresh while overlay is open
    if !app.overlay.is_active()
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
            Overlay::None => unreachable!(),
        };
        return Ok(keymap::resolve(ctx, key));
    }

    let ctx = match app.active_panel {
        Panel::FileList => InputContext::FileList,
        Panel::DiffView if app.conflict_state.is_some() => InputContext::ConflictNav,
        Panel::DiffView => InputContext::DiffView,
    };

    Ok(keymap::resolve(ctx, key))
}
