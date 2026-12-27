---
paths:
  - "src/**/*.rs"
  - "tests/**/*.rs"
---

# Rust Testing

Extends the universal testing rules with Rust-specific patterns. Also load `ce:writing-tests` for the general approach.

## Commands

```bash
cargo test                         # All tests
cargo test test_compute_diff       # Pattern match by test name
cargo test -- --nocapture          # Show println!/dbg! output
cargo test -- --test-threads=1     # Serialize when tests share filesystem state
```

## Patterns

- Use `tempfile::TempDir` for any test that touches the filesystem (libgit2 needs a real working tree). Drop it at the end of the test — no manual cleanup.
- Prefer table-driven tests with a `Vec<(input, expected)>` and a single assertion loop over copy-pasted `#[test]` functions when exercising the same code path with varied inputs.
- Test diff behavior at the `compute_diff` level rather than through the full `App::update` cycle — it is pure over `(old, new) -> (left, right, hunks)` and far cheaper to assert on.
