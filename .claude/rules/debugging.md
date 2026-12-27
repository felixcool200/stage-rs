# Debugging

When investigating a bug, unexpected behavior, or a failing test, find and state the root cause before proposing a fix.

## Project specifics

- The app follows TEA: reproduce by identifying the `Message` that produced the bad state, then trace `App::update` in `app.rs`.
- For diff bugs, the source of truth is `git/diff.rs` — print the `DiffLine`s and `Hunk` ranges `compute_diff` produced, not the rendered output.
- For key-routing bugs, check which `InputContext` `event.rs::poll_event` selects, then that context's table in `keymap.rs`. The footer hint picks its context separately in `ui/status_bar.rs`; keep the two in sync.
- Auto-refresh fires every 2s in normal mode and is suppressed while an overlay, the `/` filter, or the which-key popup is open; intermittent state resets usually point here.
