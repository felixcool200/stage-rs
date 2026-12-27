# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Build & Test Commands

```bash
cargo build                        # Debug build
cargo run                          # Build and run
cargo run -- /path/to/repo         # Run against specific repo
cargo test                         # Run all tests
cargo test test_compute_diff       # Run tests matching name pattern
cargo test -- --nocapture          # Show println!/dbg! output
cargo clippy                       # Lint
cargo fmt                          # Format
```

## Product shape

stage-rs is a **read-only** viewer. An AI agent (or the user, in another terminal) stages, commits, stashes, rebases, and resolves conflicts; stage-rs shows the result. Do not add features that write to the repository, index, refs, or working tree. Switching which worktree is being viewed is fine — it only changes what the viewer reads.

## Architecture

**TEA (The Elm Architecture) pattern** — the entire app follows a unidirectional data flow:

1. **Event** → `event.rs` polls crossterm key events, resolves them via `keymap.rs` into a `Message`
2. **Update** → `app.rs` `App::update(Message)` handles all state transitions in a single match (exception: `poll_with_filter` and `poll_which_key` in `main.rs` mutate filter, selection, and popup state directly)
3. **View** → `ui/` modules render the current `App` state as ratatui widgets (pure functions, no mutation)

The main loop in `main.rs` drives this cycle and has three input paths:
- Normal mode: keymap resolution via `event.rs`
- Filter mode: character input for file search
- Which-key popup: single-key command selection

When an overlay is active, `event.rs` picks that overlay's `InputContext`; keys still resolve through the `keymap.rs` tables. Filter and which-key input skip the keymap entirely.

### Key modules

- **`app.rs`** — Central state (`App` struct), `Message` enum, `Overlay` enum for modal popups, `DiffState` for diff navigation, and `ConflictState` (defined in `conflict.rs`) for the conflict view. This is the largest file and the heart of the app.
- **`git/`** — All git2 interactions behind a `GitRepo` wrapper, all read-only. `diff.rs` computes side-by-side diffs using the `similar` crate. `log.rs` has commit log, blame, and commit diff. `status.rs` builds the file list. `refs.rs` lists branches and stashes. `worktree.rs` lists the main and linked worktrees. `test_helpers.rs` (cfg(test) only) provides the `TestRepo` fixture used across the suite.
- **`overlays/`** — Self-contained overlays that own their state, navigation, and renderer: `stash_list.rs`, `worktree_list.rs`. Other overlays still live inline in `app.rs` / `ui/popup.rs`.
- **`keymap.rs`** — Table-driven key resolution with `InputContext` (FileList, DiffView, ConflictNav, plus one per overlay) determining which bindings are active. Hint lines in the UI are derived from the same tables.
- **`ui/`** — Pure rendering. Two-panel layout: file list (30 cols fixed) + side-by-side diff (50/50 split). Overlays render on top via `popup.rs`. `diff_view.rs` also renders the conflict view and blame annotations.
- **`theme.rs`** — Color theme system (default, Dracula). `Theme` struct defines all palette colors, diff backgrounds, and conflict colors.
- **`syntax.rs`** — Syntax highlighting via syntect. `Highlighter` wraps syntect and produces ratatui `Span`s with per-line coloring.

### Testing

Tests live in `#[cfg(test)] mod tests` blocks beside the code they exercise. Unit tests on pure functions live in `git/diff.rs`, `keymap.rs`, `conflict.rs`, and `syntax.rs`. Integration tests in `git/status.rs`, `git/log.rs`, `git/refs.rs`, `git/worktree.rs`, `overlays/`, and `app.rs` drive a real `git2::Repository` via `git/test_helpers.rs::TestRepo` — a `tempfile::TempDir` + `Repository::init` with user config preset. Use `TestRepo::with_initial_commit()` when a test needs an existing HEAD; use `TestRepo::new()` for a repo with no commits yet. Because the app never writes, tests set up repository state themselves: `TestRepo::stash()` creates stashes and `TestRepo::add_worktree()` creates linked worktrees. The TUI rendering layer (`ui/`) has no tests.

### Following external changes

The viewer only learns about changes by polling: auto-refresh runs every 2 sec, but pauses while an overlay, the `/` filter, or the which-key popup is open. On refresh the selection follows the selected file by path (and status section when the file appears twice), so the view doesn't jump when the agent stages or commits something. Conflict files open in the conflict view while they still contain markers and fall back to a regular diff once the markers are gone. A failed refresh is shown in the status bar and never exits the app; if the viewed worktree was deleted, the view is emptied and the user can switch to another worktree.

### Clipboard

Yank operations pipe text to system clipboard tools (`wl-copy`, `xclip`, or `xsel`) — no clipboard library dependency.

## Dependencies

- **ratatui 0.29** + **crossterm 0.28** — TUI framework and terminal backend
- **git2 0.19** — libgit2 bindings (all git operations). It has no `Repository::commondir`; `git/worktree.rs` derives it from the linked worktree's gitdir path instead.
- **similar 2** — Text diffing engine (with `text` feature)
- **color-eyre 0.6** — Error handling
- **syntect 5** — Syntax highlighting (default syntaxes/themes, regex-onig backend)
- `instability` pinned to 0.3.7 in Cargo.lock for rustc 1.87 compatibility

## Special patterns to know

- `main.rs` has `poll_*` functions for the filter and which-key input modes. The main loop dispatches to the right one based on current app state.
- `Overlay` variants: GitLog, StashList, WorktreeList, BranchList, CommitDetail. Each has an `InputContext` in `keymap.rs` and a renderer in `ui/popup.rs` or `overlays/`.
- Switching worktree replaces `App.repo` with a `GitRepo` opened at the new path and resets view state.
