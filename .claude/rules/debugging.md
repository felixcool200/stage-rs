# Debugging

When investigating a bug, unexpected behavior, or a failing test, load the `ce:systematic-debugging` skill before proposing fixes.

## Project specifics

- The app follows TEA: reproduce by identifying the `Message` that produced the bad state, then trace `App::update` in `app.rs`.
- For diff bugs, the source of truth is `git/diff.rs` — print the `DiffLine`s and `Hunk` ranges `compute_diff` produced, not the rendered output.
- TUI-only bugs (rendering glitches, key routing) often resolve to the wrong `InputContext` in `keymap.rs` or an `Overlay` variant short-circuiting the keymap path.
- Auto-refresh fires every 2s in normal mode and is suppressed when an overlay is open; intermittent state resets usually point here.
