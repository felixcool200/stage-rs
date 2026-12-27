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

stage-rs is for reviewing code written by AI agents. The reviewer reads diffs, comments on lines, and copies the comments out as one prompt for the agent.

It is a **read-only** viewer of the repository. An AI agent (or the user, in another terminal) stages, commits, stashes, rebases, and resolves conflicts; stage-rs shows the result. Do not add features that write to the repository, index, refs, or working tree. Switching which worktree is being viewed is fine — it only changes what the viewer reads. Reviews are stored under `$XDG_DATA_HOME/stage-rs` (normally `~/.local/share/stage-rs`), never in the repository.

## Architecture

**TEA (The Elm Architecture) pattern** — the entire app follows a unidirectional data flow:

1. **Event** → `event.rs` polls crossterm key events, resolves them via `keymap.rs` into a `Message`
2. **Update** → `app.rs` `App::update(Message)` handles all state transitions in a single match (exception: `poll_with_filter` and `poll_which_key` in `main.rs` mutate filter and popup state directly)
3. **View** → `ui/` modules render the current `App` state as ratatui widgets (pure functions, no mutation)

The main loop in `main.rs` drives this cycle and has these input paths:
- Normal mode: keymap resolution via `event.rs`
- Filter mode: character input for file search
- Which-key popup: single-key command selection
- Comment box and file picker (`App::is_typing`): raw terminal events go through `App::handle_text_event`

When an overlay is active, `event.rs` picks that overlay's `InputContext`; otherwise `App::panel_context` does. Keys still resolve through the `keymap.rs` tables. Filter, which-key, comment, and file picker input skip the keymap entirely.

### Key modules

- **`app.rs`** — Central state (`App` struct), `Message` enum, `Overlay` enum for modal popups, `DiffState` for diff navigation, and `ConflictState` (defined in `conflict.rs`) for the conflict view. This is the largest file and the heart of the app.
- **`git/`** — All git2 interactions behind a `GitRepo` wrapper, all read-only. `diff.rs` computes side-by-side diffs using the `similar` crate. `log.rs` has commit log, blame, and commit diff. `status.rs` builds the file list. `refs.rs` lists branches and stashes. `worktree.rs` lists the main and linked worktrees. `test_helpers.rs` (cfg(test) only) provides the `TestRepo` fixture used across the suite.
- **`review.rs`** — `Comment` (line range, quoted code, text), `build_prompt`, and `Store`, which keeps unsent comments as JSON per worktree and sent prompts as Markdown files with metadata on top. `App::new` uses a dummy store in tests; set `app.store` to a temp dir when a test saves anything.
- **`text_input.rs`** — Multi-line text editing for the comment box.
- **`overlays/`** — Overlays that own their renderer, and their state where they have any: `comment_draft.rs`, `comment_list.rs`, `file_picker.rs`, `prompt_history.rs`, `stash_list.rs`, `worktree_list.rs`. Other overlays still live inline in `app.rs` / `ui/popup.rs`.
- **`keymap.rs`** — Table-driven key resolution with `InputContext` (FileList, DiffView, Select, ConflictNav, plus one per overlay) determining which bindings are active. Hint lines in the UI are derived from the same tables.
- **`ui/`** — Pure rendering. Two-panel layout: file list (30 cols fixed) + side-by-side diff (50/50 split, or only the new side for new and unchanged files). Overlays render on top via `popup.rs`. `diff_view.rs` also renders the conflict view and blame annotations.
- **`theme.rs`** — Color theme system (default, Dracula). `Theme` struct defines all palette colors, diff backgrounds, and conflict colors.
- **`syntax.rs`** — Syntax highlighting via syntect. `Highlighter` wraps syntect and produces ratatui `Span`s with per-line coloring.

### Testing

Tests live in `#[cfg(test)] mod tests` blocks beside the code they exercise. Unit tests on pure functions live in `git/diff.rs`, `keymap.rs`, `conflict.rs`, `review.rs`, `text_input.rs`, and `syntax.rs`. Integration tests in `git/status.rs`, `git/log.rs`, `git/refs.rs`, `git/worktree.rs`, `overlays/`, and `app.rs` drive a real `git2::Repository` via `git/test_helpers.rs::TestRepo` — a `tempfile::TempDir` + `Repository::init` with user config preset. Use `TestRepo::with_initial_commit()` when a test needs an existing HEAD; use `TestRepo::new()` for a repo with no commits yet. Because the app never writes, tests set up repository state themselves: `TestRepo::stash()` creates stashes and `TestRepo::add_worktree()` creates linked worktrees. The TUI rendering layer (`ui/`) has a few tests in `ui.rs`, which draw to a `TestBackend`.

### Following external changes

The viewer only learns about changes by polling: auto-refresh runs every 2 sec, but pauses while an overlay, the `/` filter, the which-key popup, or the comment box is open, and while lines are being selected. On refresh the selection follows the selected file by path (and status section when the file appears twice), so the view doesn't jump when the agent stages or commits something. Conflict files open in the conflict view while they still contain markers and fall back to a regular diff once the markers are gone. A failed refresh is shown in the status bar and never exits the app; if the viewed worktree was deleted, the view is emptied and the user can switch to another worktree.

### Clipboard

Yank operations pipe text to system clipboard tools (`wl-copy`, `xclip`, or `xsel`) — no clipboard library dependency.

## Dependencies

- **ratatui 0.29** + **crossterm 0.28** — TUI framework and terminal backend
- **git2 0.19** — libgit2 bindings (all git operations). It has no `Repository::commondir`; `git/worktree.rs` derives it from the linked worktree's gitdir path instead.
- **similar 2** — Text diffing engine (with `text` feature)
- **color-eyre 0.6** — Error handling
- **serde 1** + **serde_json 1** — Storage of unsent review comments
- **syntect 5** — Syntax highlighting (default syntaxes/themes, regex-onig backend)
- `instability` pinned to 0.3.7 in Cargo.lock for rustc 1.87 compatibility

## Special patterns to know

- `main.rs` has `poll_*` functions for the filter and which-key input modes. The main loop dispatches to the right one based on current app state.
- `Overlay` variants: GitLog, StashList, WorktreeList, BranchList, CommitDetail, CommentList, PromptHistory, FilePicker. Each has an `InputContext` in `keymap.rs` and a renderer in `ui/popup.rs` or `overlays/`.
- `DiffLine.content` has tabs expanded for display. Use `source()` for text that leaves the app, and `line_no` for file line numbers; display rows are not file lines.
- `App.opened_file` is a file from the file picker without changes. While it is set, it is shown instead of the selected entry; moving in the file list clears it.
- Switching worktree replaces `App.repo` with a `GitRepo` opened at the new path and resets view state.
