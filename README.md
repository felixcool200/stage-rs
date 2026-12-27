# stage-rs

Review code written by AI agents, from the terminal. Built in Rust.

stage-rs is made for watching an AI agent work: the agent stages, commits, and resolves conflicts; stage-rs shows you what changed, as it happens. Select the lines you have something to say about, write a comment, and send the whole review to the agent as one prompt. It never writes to your repository.

![MIT License](https://img.shields.io/badge/license-MIT-blue.svg)

## Features

- **Review comments** on any lines of a diff, turned into a prompt with file, line numbers, and the quoted code
- **Agents can ask for a review** — they open stage-rs next to themselves and get your comments back, without copying
- **Prompt history** — every prompt is saved, so you can mark what worked and look back at it
- **Side-by-side diff view** with syntax highlighting, for staged, unstaged, and untracked files
- **Auto-refresh** every 2 seconds — the selection follows the file you're looking at as it moves between sections
- **Review commits** — open one from the git log to read and comment on it like any other change
- **Go to definition** — open `$EDITOR` at the line you are on, look things up there, and quit to come back to the review
- **Git blame** annotations inline with diffs
- **Find any file** with `/`, changed or not, with the same fuzzy search as Helix
- **Context-sensitive commands** via Space (which-key style popup)

## Install

```
cargo install --locked --path .
```

## Usage

```
stage-rs              # current directory
stage-rs /path/to/repo
```

With several agents in separate worktrees, open one stage-rs in each. Comments are kept per worktree.

### Navigation

| Key | Action |
|-----|--------|
| `↑`/`↓` | Navigate files / jump between hunks (or scroll, if there is only one) |
| `Shift+↑`/`↓`/`←`/`→` | Scroll the diff |
| `PageUp`/`PageDown` | Scroll a page, or move the selection a page |
| `→`/`Enter` | File list → diff |
| `←`/`q`/`Esc` | Diff → file list; `q`/`Esc` also close lists and cancel a selection |
| `Space` | Open commands menu |
| `/` | Find a file, also one without changes, to read or comment on it |
| `Space` `q`, `Ctrl+C` | Quit |

### Reviewing

1. Press `Enter` in a diff to start selecting at the current hunk, or at the top of the screen if you have scrolled away from it. You can select any line, changed or not. `↑`/`↓` moves the line, `Shift+↑`/`↓` selects more lines. The footer says `SELECT` with the lines you have; outside this mode, `Shift+↑`/`↓` only scrolls.
2. Press `Enter` again, write a question or a request, and press `Enter` to save it (`Alt+Enter` for a new line). Commented lines get a `●`.
3. When you are done, press `Space` then `p`. If the top line says `agent waiting`, the agent gets all comments as one prompt. Otherwise they are copied; paste them to the agent.

| Key | Action |
|-----|--------|
| `Space` `c` | List comments: go to (`Enter`), edit (`e`), delete (`d`) |
| `Space` `p` | Send the review to the waiting agent, or copy it if none is waiting, and move its comments to the history. Without new comments, it tells the agent so, or copies the last prompt again |
| `Space` `h` | Prompt history: copy again (`y`), mark as worked (`+`) or not (`-`) |

To see what a function does, press `o` on its line. That opens `$EDITOR` there; in Helix, put the cursor on the name (`/name`, `Enter`), then `gd` goes to the definition and `Ctrl-o` back. When you quit the editor, the review is as you left it.

Auto-refresh pauses while you select and write, so the code doesn't move under you.

Unsent comments survive a restart. Sent prompts are Markdown files in `~/.local/share/stage-rs/prompts` (or under `$XDG_DATA_HOME`), with the branch, commit, and result at the top. You can add your own notes there, or ask an agent to look for patterns in what worked.

### Let the agent ask for a review

`stage-rs` must be on the agent's `PATH`, also on remote machines. Then give the agent the skill, for Claude Code like this:

```
mkdir -p ~/.claude/skills/stage-rs
stage-rs --skill > ~/.claude/skills/stage-rs/SKILL.md
```

It tells the agent to open stage-rs in a split when it has changed code (herdr, tmux, or whatever it runs in), and to wait for your review. Run it again after updating stage-rs.

| Command | What it does |
|---------|--------------|
| `stage-rs wait` | Waits until you send a review of this worktree, and prints it |
| `stage-rs last` | Prints the last review of this worktree right away |
| `stage-rs --skill` | Prints the skill |

### Other commands

| Key | Action |
|-----|--------|
| `Space` `B` | Blame, in a diff |
| `Space` `l` | Git log: `Enter` shows the files of a commit, `q` in the file list goes back to your changes |
| `Space` `r` | Refresh |
| `Space` `T` | Next theme |

## License

MIT
