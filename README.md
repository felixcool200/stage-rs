# stage-rs

A fast, read-only git viewer with side-by-side diffs, built in Rust.

stage-rs is made for watching an AI agent work: the agent stages, commits, and resolves conflicts; stage-rs shows you what changed, as it happens. It never writes to your repository.

![MIT License](https://img.shields.io/badge/license-MIT-blue.svg)

## Features

- **Side-by-side diff view** with syntax highlighting, for staged, unstaged, and untracked files
- **Auto-refresh** every 2 seconds — the selection follows the file you're looking at as it moves between sections
- **Worktree switcher** — jump between the main worktree and every linked one
- **Merge conflict view** — ours and theirs side by side, one conflict at a time
- **Git log** with full side-by-side commit diffs
- **Branch and stash lists**
- **Git blame** annotations inline with diffs
- **Clipboard yank** — copy file names, hunks, or commit hashes
- **File search/filter** with `/`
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

### Navigation

| Key | Action |
|-----|--------|
| `↑`/`↓` | Navigate files / jump between hunks |
| `Shift+↑`/`↓`/`←`/`→` | Scroll the diff |
| `→`/`Enter` | File list → diff |
| `←` | Diff → file list |
| `Space` | Open commands menu |
| `/` | Filter file list |
| `q` | Quit (or close an overlay / leave the conflict view) |
| `Ctrl+C` | Quit |

### Commands (Space on the Repository row)

| Key | Action |
|-----|--------|
| `w` | Worktrees — pick one to view |
| `l` | Git log |
| `b` | Branches |
| `s` | Stashes |
| `r` | Refresh |
| `T` | Next theme |

## License

MIT
