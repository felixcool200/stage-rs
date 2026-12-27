# Debugging

When investigating a bug, unexpected behavior, or a failing test, find and state the root cause before proposing a fix.

## Project specifics

- The app follows TEA: reproduce by identifying the `Message` that produced the bad state, then trace `App::update` in `app.rs`.
- For diff bugs, the source of truth is `git/diff.rs` — print the `DiffLine`s and `Hunk` ranges `compute_diff` produced, not the rendered output.
- For key-routing bugs, check which `InputContext` applies (`App::panel_context`, or the overlay's in `event.rs::poll_event`), then that context's table in `keymap.rs`.
- Auto-refresh fires every 2s in normal mode and is suppressed while an overlay, the `/` filter, the which-key popup, or the comment box is open, and while lines are being selected; intermittent state resets usually point here.
