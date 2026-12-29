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

stage-rs is for reviewing code written by AI agents. The reviewer reads diffs, comments on lines, and sends the comments to the agent as one prompt: to an agent that runs `stage-rs wait`, or else through the clipboard.

It is a **read-only** viewer of the repository. An AI agent (or the user, in another terminal) stages, commits, stashes, rebases, and resolves conflicts; stage-rs shows the result. Do not add features that write to the repository, index, refs, or working tree. `d` goes to a definition, `r` lists references, and `k` shows a name's type and documentation, so that the reviewer can look things up and comment there without leaving. That is all stage-rs uses language servers for: no diagnostics, completion, or edits. `o` opens `$EDITOR`; what the user does there is up to them. Reviews are stored under `$XDG_DATA_HOME/stage-rs` (normally `~/.local/share/stage-rs`), never in the repository.

## Architecture

**TEA (The Elm Architecture) pattern** — the entire app follows a unidirectional data flow:

1. **Event** → `event.rs` polls crossterm key events, resolves them via `keymap.rs` into a `Message`
2. **Update** → `app.rs` `App::update(Message)` handles all state transitions in a single match (exception: `poll_which_key` in `main.rs` closes its popup directly)
3. **View** → `ui/` modules render the current `App` state as ratatui widgets (pure functions, no mutation)

The main loop in `main.rs` drives this cycle and has these input paths:
- Normal mode: keymap resolution via `event.rs`
- Which-key popup: single-key command selection
- Comment box, file picker, search in files, and the letters on names (`App::is_typing`): raw terminal events go through `App::handle_text_event`

When an overlay is active, `event.rs` picks that overlay's `InputContext`; otherwise `App::panel_context` does. Keys still resolve through the `keymap.rs` tables. Which-key, comment, file picker, and search input skip the keymap entirely.

### Key modules

- **`app.rs`** — Central state (`App` struct), `Message` enum, `Overlay` enum for modal popups, and `DiffState` for diff navigation. This is the largest file and the heart of the app.
- **`git/`** — All git2 interactions behind a `GitRepo` wrapper, all read-only. `diff.rs` computes side-by-side diffs using the `similar` crate. `log.rs` has the commit log and blame. `DiffSource` says which change of a file is shown: working tree, staged, or a commit. `status.rs` builds the file list from the same diffs as `git status`, renames included. `test_helpers.rs` (cfg(test) only) provides the `TestRepo` fixture used across the suite.
- **`review.rs`** — `Comment` (line range, quoted code, text), `build_prompt`, and `Store`, which keeps unsent comments as JSON per worktree and sent prompts as Markdown files with metadata on top. A file in `waiting/` that `stage-rs wait` keeps touching shows that an agent waits; sending the review renames it to `.unread`, and `wait` then prints the last prompt. `.unread` is there until an agent has the review, so a `wait` that starts too late still gets it. `App::new` uses a dummy store in tests; set `app.store` to a temp dir when a test saves anything.
- **`lsp.rs`** — Go to definition, references, and hover. One thread per language server, so a slow server never blocks the screen; the main loop collects the answer with `App::check_lookup`. The main loop also starts the server (`App::start_server`) when a diff in its language is entered, so that it has read the project by the first question. It doesn't start with stage-rs, since it can take a lot of memory. If it can't start, only the first question tells. `SERVERS` lists the languages. A newer question cancels the one being answered. A list of uses is answered at once, and which function each use is in (`Location::scope`) follows file by file. Servers can answer too early with too little: see `answer`, `read_mentions`, `drop_old_uses`, and `tell_changes` for what each needs. Looking at a change must not run its code, so rust-analyzer gets no build scripts, procedural macros, or compiler wrappers: see `Client::start` and `initialize`. The servers can write their own files in the repository (`target/`, `.clangd/`, `.cache/`); stage-rs itself still writes nothing.
- **`markdown.rs`** — Splits what a server tells about a name into code, which `hover.rs` colours like the diff, and plain text. It knows only the Markdown that the three servers send.
- **`search.rs`** — Finds a text in the project's files, on all cores and in the background (`Lsp::run`). Each key that is typed starts a new search, and stops the one before.
- **`text_input.rs`** — Multi-line text editing for the comment box.
- **`overlays/`** — Overlays that own their renderer, and their state where they have any: `comment_draft.rs`, `comment_list.rs`, `file_picker.rs`, `hover.rs`, `prompt_history.rs`, `references.rs`. The search in files is a list of references with a `search`, so that both have the code preview and the way back. `Search.only` limits it to the file that is shown (`/`). `picker.rs` is what it shares with the file picker: the query, its keys, and the window. Other overlays still live inline in `app.rs` / `ui/popup.rs`.
- **`keymap.rs`** — Table-driven key resolution with `InputContext` (FileList, DiffView, plus one per overlay) determining which bindings are active. Hint lines in the UI are derived from the same tables.
- **`ui/`** — Pure rendering. Two-panel layout: file list (30 cols fixed) + side-by-side diff (50/50 split, or only the new side for new and unchanged files). Overlays render on top via `popup.rs`. `diff_view.rs` also renders blame annotations.
- **`theme.rs`** — Color theme system (default, Dracula). `Theme` struct defines all palette colors and diff backgrounds.
- **`syntax.rs`** — Syntax highlighting via syntect. `Highlighter` wraps syntect and produces ratatui `Span`s with per-line coloring.

### Testing

Tests live in `#[cfg(test)] mod tests` blocks beside the code they exercise. Unit tests on pure functions live in `git/diff.rs`, `keymap.rs`, `lsp.rs` (against a fake server), `review.rs`, `text_input.rs`, `syntax.rs`, and `overlays/`. Integration tests in `git/status.rs`, `git/log.rs`, and `app.rs` drive a real `git2::Repository` via `git/test_helpers.rs::TestRepo` — a `tempfile::TempDir` + `Repository::init` with user config preset. Use `TestRepo::with_initial_commit()` when a test needs an existing HEAD; use `TestRepo::new()` for a repo with no commits yet. Because the app never writes, tests set up repository state themselves: `TestRepo::add_worktree()` creates linked worktrees. The TUI rendering layer (`ui/`) has a few tests in `ui.rs`, which draw to a `TestBackend`.

### Following external changes

The viewer only learns about changes by polling: auto-refresh runs every 2 sec, but pauses while an overlay, the which-key popup, or the comment box is open, and while more than one line is selected. When the shown file changes, `DiffState::cursor_in` keeps the cursor on the same code. On refresh the selection follows the selected file by path (and status section when the file appears twice), so the view doesn't jump when the agent stages or commits something. A conflicted file is shown as a regular diff against HEAD, markers included. A failed refresh is shown in the status bar and never exits the app; if the viewed worktree was deleted, the view is emptied.

### Agents

`SKILL.md` is the skill that `stage-rs --skill` prints. It is compiled in, and is the only place that knows about herdr, tmux, and other multiplexers; keep that out of the code. Update it when the commands change.

### Clipboard

Text is copied by piping it to system clipboard tools (`wl-copy`, `xclip`, or `xsel`), or else, and always over SSH, with the escape sequence OSC 52 — no clipboard library dependency. A terminal doesn't answer, so messages say when the text went that way.

## Dependencies

- **ratatui 0.29** + **crossterm 0.28** — TUI framework and terminal backend. The feature `unstable-rendered-line-info` counts the rows of wrapped text, to scroll it
- **git2 0.19** — libgit2 bindings (all git operations), without its SSH and HTTPS features. Don't use its `blame_buffer`: it mixes up the lines.
- **similar 2** — Text diffing engine (with `text` feature)
- **color-eyre 0.6** — Error handling
- **serde 1** + **serde_json 1** — Storage of unsent review comments, and messages to language servers
- **syntect 5** — Syntax highlighting (default syntaxes/themes, regex-onig backend). Slow, so `syntax.rs` caches the colours of each line; every key press redraws the screen.
- **nucleo-matcher 0.3** — Fuzzy matching in the file picker, the same as in Helix
- `instability` pinned to 0.3.7 in Cargo.lock for rustc 1.87 compatibility

## Special patterns to know

- `Overlay` variants: GitLog, CommentList, PromptHistory, References, Hover, FilePicker. Each has an `InputContext` in `keymap.rs`, except FilePicker, where one types, and a renderer in `ui/popup.rs` or `overlays/`.
- `DiffLine.content` has tabs expanded for display. Use `source()` for text that leaves the app, and `line_no` for file line numbers; display rows are not file lines.
- Control characters in reviewed code must never reach the terminal. `ui::render` replaces them in the finished frame, so views can draw text as it is.
- There is no selection mode: `DiffState.selection` is always there, usually one row (the cursor). Keys by themselves act on the code at the cursor; the Space menu (`build_which_key_entries`) is for the whole review and rarer commands.
- `App.pending_editor` is set by `Message::OpenEditor`; the main loop then hands the terminal to `$EDITOR` and takes it back when it exits.
- `App.commit` is the commit being reviewed. Its files then fill `file_entries`, so the file list, diff, and comments work the same as for uncommitted changes. `Comment.commit` ties a comment to it.
- `App.trail` holds the lines where names were looked up, for `Esc`, with the list of references if one was open. Choosing another file clears it. A definition in a library is shown by its absolute path, and can be commented on like any other file.
- `App.opened_file` is a file without changes, from the file picker or a definition. While it is set, it is shown instead of the selected entry; moving in the file list clears it.
