# stage-rs

Review code written by AI agents, from the terminal. Built in Rust.

stage-rs is made for watching an AI agent work: the agent stages, commits, and resolves conflicts; stage-rs shows you what changed, as it happens. Select the lines you have something to say about, write a comment, and send the whole review to the agent as one prompt. It never writes to your repository.

![MIT License](https://img.shields.io/badge/license-MIT-blue.svg)

## Features

- **Review comments** on any lines of a diff, turned into a prompt with file, line numbers, and the quoted code
- **Agents can ask for a review** — they open stage-rs next to themselves and get your comments back, without copying
- **Prompt history** — every prompt is saved, so you can mark what worked and look back at it
- **Side-by-side diff view** with syntax highlighting, for staged, unstaged, and untracked files. Renamed files are compared with their old version
- **Auto-refresh** every 2 seconds — the selection follows the file you're looking at as it moves between sections
- **Review commits** — open one from the git log to read and comment on it like any other change
- **Go to definition** (`d`), **references** (`r`), and **hover** (`k`) in Rust, Python, and C/C++. Comment on what you find there, and go back with `Esc`
- **Search** in the file with `/`, or in all files with `Space` `/`, in any language
- **Git blame** annotations inline with diffs
- **Find any file** with `Space` `f`, changed or not, with the same fuzzy search as Helix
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

### Keys

A key by itself acts on the code you are looking at. `Space` opens a menu for what concerns the whole review, or is needed less often.

In the file list, `↑`/`↓` chooses a file and `Enter`, `→`, or `n` goes to its first change. There, a cursor marks the line you are on:

| Key | Action |
|-----|--------|
| `↑`/`↓`, `PageUp`/`PageDown` | Move the cursor |
| `Shift+↑`/`↓` | Select more lines |
| `Enter` | Comment on the line, or the selected lines |
| `y` | Copy the line, or the selected lines, with the file and line numbers, such as to ask a colleague |
| `d` | Go to a definition, also in a library |
| `r` | List the uses of a name in the repository |
| `k`, `Space` `k` | Show the type and documentation of a name |
| `n`/`N` | Next or previous change, on through the other files |
| `Esc`/`q` | One step back: drop the selection, return from a definition or a use, go to the file list. In the file list, leave a commit |
| `←` | Straight to the file list |
| `Shift+←`/`→` | Scroll sideways |
| `o` | Open `$EDITOR` at the line. When you quit it, the review is as you left it |
| `Space` `f` | Find a file, also one without changes, to read or comment on it |
| `/` | Search for a text in this file |
| `Space` `/` | Search for a text in all files of the repository |
| `Space` | Menu |
| `Space` `q`, `Ctrl+C` | Quit |

### Reviewing

1. Go through the changes with `n`. You can comment on any line, changed or not.
2. Press `Enter`, write a question or a request, and press `Enter` to save it (`Alt+Enter` for a new line). Commented lines get a `●`.
3. When you are done, press `Space` then `s`. If the top line says `agent waiting`, the agent gets all comments as one prompt. Otherwise they are copied; paste them to the agent.

| Key | Action |
|-----|--------|
| `Space` `c` | List comments: go to (`Enter`), edit (`e`), delete (`d`) |
| `Space` `s` | Send the review to the waiting agent, or copy it if none is waiting, and move its comments to the history. Without new comments, it tells the agent so, or copies the last prompt again |
| `Space` `h` | Prompt history: copy again (`y`), mark as worked (`+`) or not (`-`) |

### Copying

Text is copied with `wl-copy`, `xclip`, or `xsel`. Over SSH, or if none of them works, it goes through the terminal to the computer you sit at, and the message says so. The terminal has to allow this (OSC 52): kitty and herdr do, and tmux does with `set -g set-clipboard on`. stage-rs can't tell if the terminal refuses.

### Looking things up

Press `k` to read the type and documentation of a name on the line, `d` to go to its definition, or `r` to see where it is used, such as to check that every caller was updated. The list shows which function each use is in, and the code around the selected one. With several names on the line, each gets a letter to press.

Where you arrive you can comment, or look up the next name. `Esc` takes you back, one step at a time. From a use, that is the list, so you can go through all of them.

`Space` `/` finds a text in every file of the repository, new ones included, such as to see whether something exists already, or where a setting is used. The list follows what you type, as when you find a file, with the code around the selected line below it. After `Enter`, `Esc` takes you back to the list, to open the next line or change the text. Capitals only matter if you type them. It shows up to 1000 lines, and skips binary files, links, and files over 20 MB. `/` does the same in the file you are in, also one of a library. Both search the files as they are now, so not in removed lines.

The other keys use the language's own server, which has to be installed: `rust-analyzer`, `pyright-langserver`, or `clangd`. It starts when you go to a change in its language, and has to read the project before it can answer, which can take a while in a large one. It can use a lot of memory: rust-analyzer takes 900 MB for stage-rs itself. In a large C/C++ project, the list of uses can be incomplete if reading the files that mention the name takes more than a minute. It then runs until you quit stage-rs. Language servers can write their own files in the project, such as `target/`, `.clangd/`, or a missing `Cargo.lock`, as they do with an editor.

Looking at a Rust change doesn't run the project's build scripts, procedural macros, or compiler wrappers, since you may not have read them yet. So names that only exist in generated code are not found. A `rust-toolchain.toml` with a `path` to a toolchain in the project is still followed, and that toolchain runs: look at that file first if you don't trust where the code comes from.

Only code as it is now can be looked up: not removed lines, and not lines of an old commit that have changed since.

When an agent changes the file you are in, the cursor stays on the same code. Auto-refresh pauses while you have several lines selected, and while you write.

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
| `Space` `B` | Blame, in a diff. `staged` marks lines that are staged but not committed |
| `Space` `l` | Git log: `Enter` shows the files of a commit, `q` in the file list goes back to your changes |
| `Space` `T` | Next theme |

## License

MIT
