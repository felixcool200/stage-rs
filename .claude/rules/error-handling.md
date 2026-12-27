---
paths:
  - "src/**/*.rs"
---

# Error Handling

When designing error propagation or writing new `?`/`Result` chains, load the `ce:handling-errors` skill.

## Project specifics

- This crate uses `color-eyre` for error reporting. Prefer `eyre::Result<T>` and `wrap_err` / `wrap_err_with` to attach context at boundaries — do not invent a custom error enum unless a variant is matched on.
- Errors from `git2` lose their operation context once they cross a function boundary. Wrap them at the call site: `repo.find_commit(oid).wrap_err_with(|| format!("find commit {oid}"))?`.
- TUI rendering code (`ui/`) must not panic on bad input. Convert `Result::Err` into a visible status message rather than propagating up to the main loop, which would tear down the terminal.
- Errors while loading a view (status, diff, log, blame, worktree list) go to `status_message` so the viewer keeps running — do not swallow them.
