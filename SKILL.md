---
name: stage-rs
description: "Let the user review your code changes in stage-rs, a terminal diff viewer, and get their comments back. Use when you have finished changing code in a git repository, before you say you are done, and when the user asks to review your changes or tells you to read their review. Do not use when you only answered a question or changed nothing."
---

# stage-rs

stage-rs shows the user your changes, committed or not, and lets them comment on lines. You open it next to yourself and wait. When the user sends the review, you get it as the output of a command.

Run all commands from the worktree you changed. Every worktree has its own reviews.

## 1. Open stage-rs next to you

Skip this if the stage-rs you opened earlier for this worktree is still running. Keep the pane ID to check that.

Open it in a split without moving the user's focus, and start it so that the split closes when the user quits:

- **herdr** (`HERDR_ENV=1`). Take the new pane ID from `.result.pane.pane_id` in the first output:

  ```bash
  herdr pane split --current --direction right --cwd "$PWD" --no-focus
  herdr pane run <pane-id> "exec stage-rs"
  ```

- **tmux** (`TMUX` is set):

  ```bash
  tmux split-window -d -h -t "$TMUX_PANE" -c "$PWD" -P -F '#{pane_id}' stage-rs
  ```

- **Another terminal multiplexer**: use its own command for a split. Look it up with its `--help`.
- **None of these**: ask the user to run `stage-rs` in this folder in another terminal.

Never run `stage-rs` without a subcommand in your own shell. It is a full-screen program and would hang.

## 2. Wait for the review

```bash
stage-rs wait
```

It prints the review and exits when the user sends it. That can take minutes or hours, so run it in the background if you can be told when it exits. Otherwise use the longest timeout you have. If it is stopped before the review arrives, run it again. It prints a review sent in the meantime right away.

Tell the user in one line that you are waiting for their review.

Don't change files while you wait: the user is reading them.

## 3. Work through the review

- Answer every question before you change anything. A question is not a request for a change.
- Address every comment, by its number. Say so if you disagree with one.
- If the user has no comments, you are done.
- If you changed code because of the review, go back to step 2.

## If the review doesn't reach you

`stage-rs last` prints the latest review of this worktree right away. Use it when the user says they have sent a review and you weren't waiting.
