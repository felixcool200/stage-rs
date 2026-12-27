# Let Agents Ask for a Review

> **Status:** BUILT: `wait`, `last`, `--skill`, and the skill for herdr and tmux. Not built: `reply` (see Later) and rex.

## Why

Today a review reaches the agent by copy and paste. That is a manual step between two things that already run side by side, and on a remote machine the prompt probably never reaches your own clipboard: `clipboard.rs` uses the clipboard tools of the machine stage-rs runs on.

## The idea

stage-rs gets a few commands that any agent can run. A skill tells the agent when to run them, and how to open stage-rs in the terminal tool it happens to be in: herdr, tmux, rex, or none.

stage-rs itself knows nothing about those tools. Supporting another one means a few more lines in the skill, not more code.

## How it should feel

1. The agent finishes a change. It opens stage-rs in a split next to itself and runs `stage-rs wait`.
2. You see the split, with `agent waiting` at the top. You review as usual.
3. `Space` `p` sends the review. `stage-rs wait` prints it and exits, so the agent gets it as the result of its command and carries on with everything it knows.
4. The split stays open. Auto-refresh shows the fixes, and the agent waits again when it is done.

If no agent is waiting, `Space` `p` copies, as today.

## The commands

| Command | What it does |
|---|---|
| `stage-rs wait` | Waits until you send a review of this worktree, prints it, and exits |
| `stage-rs last` | Prints the last review of this worktree right away. For agents that can't wait: tell them "read my review" |
| `stage-rs --skill` | Prints the skill, so it always matches the installed version. herdr does the same |
| `stage-rs reply <id> "..."` | Later, see below |

## The skill

Roughly what it should say:

- Ask for a review when you have changed code and are done, not when you only answered a question.
- Don't open a second stage-rs if there already is one for this worktree.
- Open it in a split, depending on where you are:
  - **herdr** (`HERDR_ENV=1`): `herdr pane split --current --direction right --cwd "$PWD" --no-focus`, then `herdr pane run <new pane> stage-rs`
  - **tmux** (`TMUX` is set): `tmux split-window -d -h -c "$PWD" stage-rs`
  - **rex**: to be filled in
  - **anything else**: ask the user to open stage-rs in another terminal
- Then run `stage-rs wait`, in the background if you can.
- Answer questions before changing anything, and address every comment.

## The stage-rs side

Most of it exists. Every sent prompt is already saved as a file, with its worktree at the top.

- **`stage-rs wait`** looks for a new prompt file for its worktree. While it waits it leaves a small marker file, so that stage-rs can show `agent waiting`. The waiting command keeps touching the marker, so that one left behind by a killed agent is ignored.
- **`Space` `p`** saves the prompt as now. If an agent is waiting, that is all it has to do. Otherwise it copies as well.
- **`main.rs`** has to tell commands from paths. Today the first argument is always a path.

All files stay in `~/.local/share/stage-rs`, so the repository is still never written to.

## Why not send text into the agent's window

herdr can do that (`herdr agent prompt`), and it was the first version of this plan. But stage-rs would need code for each terminal tool, would have to find the right window, and would have to check that the agent isn't in the middle of a permission question. When the agent asks for the review, none of that can go wrong.

It is still worth knowing about for agents that can't wait long for a command.

## Find out first

1. How long can each agent wait? Claude Code can run a command in the background and continue when it exits. Others may stop a command after a few minutes, and would then have to run `wait` again or use `last`.
2. Do agents follow the skill without being reminded? If not, a line in `CLAUDE.md` or a hook may be needed.
3. Do the split commands above work as written, also on a remote machine?
4. What is rex, and can it open a split from a command?

## Steps

1. Build `last` and `--skill`. Small, and useful on their own: "read my review" already works on remote machines without a clipboard.
2. Build `wait` and `agent waiting`.
3. Write the split part of the skill for herdr, and use it for a while.
4. Add tmux, rex and others as they are needed.

## Later: get the answers back

This is the bigger win. Many comments are questions, and the answers end up somewhere in the agent's chat. With `stage-rs reply 2 "..."` the agent could answer each comment, and stage-rs would show the answer by the line. You could then reply again or mark the comment as done.

It needs its own plan, but it fits here: one more command and a few more lines in the skill. Worth preparing in step 2: give each comment in the prompt an ID that stays the same, so that an answer can be matched to it.
