---
paths:
  - "src/**/*.rs"
  - "tests/**/*.rs"
---

# Testing

When writing or modifying tests, load the `ce:writing-tests` skill.
When a test passes alone but fails in a suite or behaves non-deterministically, load `ce:fixing-flaky-tests`.

## Project specifics

- All unit tests currently live alongside the code they exercise. The `git/diff.rs` module hosts the test suite for partial-staging behavior — keep new diff/hunk/line tests there.
- `tests/create_test_repo.sh` is a fixture script that builds a throwaway git repo for manual TUI verification. It is not a `cargo test` target.
- `cargo test test_apply_hunk` runs tests by name pattern; use this when iterating on a single behavior.

| Symptom | Likely cause |
|---|---|
| Test passes alone, fails in suite | Shared on-disk state (libgit2 opens real repos) |
| Random timing failures | Crossterm/ratatui buffer interactions |
