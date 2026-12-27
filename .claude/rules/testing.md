---
paths:
  - "src/**/*.rs"
  - "tests/**/*.rs"
---

# Testing

- Assert on observable behavior using real repositories, not mocks.
- Use `TestRepo` (`git/test_helpers.rs`) for anything touching a repo; each instance has its own temp dir. Create state with `write_file`, `add_and_commit`, `stash`, `add_worktree`, or git2 directly, then assert on what the viewer shows.
- Stash untracked files in tests: libgit2 can record an empty stash when a tracked file is written and stashed within the same mtime second.
- Test diff logic through `compute_diff` in `git/diff.rs`, not `App::update`, and keep new diff/hunk tests there.
- Prefer one table-driven test over copy-pasted `#[test]` functions.
- When a test is flaky, find the cause; do not add sleeps or retries.
- `tests/create_test_repo.sh [dir]` builds a throwaway repo for manual TUI checks. It is not a `cargo test` target.
