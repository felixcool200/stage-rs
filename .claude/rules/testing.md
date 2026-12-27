---
paths:
  - "src/**/*.rs"
  - "tests/**/*.rs"
---

# Testing

When writing or modifying tests, load the `ce:writing-tests` skill.
When a test passes alone but fails in a suite or behaves non-deterministically, load `ce:fixing-flaky-tests`.

## Project specifics

- All unit tests currently live alongside the code they exercise. The `git/diff.rs` module hosts the diff computation tests — keep new diff/hunk tests there.
- The app never writes to the repo, so tests create the state they need through `TestRepo` (`add_and_commit`, `stash`, `add_worktree`) or git2 directly, then assert on what the viewer shows.
- `tests/create_test_repo.sh` is a fixture script that builds a throwaway git repo for manual TUI verification. It is not a `cargo test` target.
- `cargo test test_compute_diff` runs tests by name pattern; use this when iterating on a single behavior.

| Symptom | Likely cause |
|---|---|
| Test passes alone, fails in suite | Shared on-disk state (libgit2 opens real repos) |
| Random timing failures | Crossterm/ratatui buffer interactions |
