# Preflight Checks

Before claiming a change is complete or asking to commit, load the `ce:preflight-checks` skill.

## Required for this project

```bash
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

Run all three. `cargo build` alone is insufficient — clippy catches the patterns this codebase cares about (unused bindings in `match`, redundant clones in hot diff paths) and `fmt` is enforced.
