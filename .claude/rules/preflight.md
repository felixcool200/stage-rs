# Preflight Checks

Before claiming a change is complete or asking to commit, run the checks below and fix what they report.

## Required for this project

```bash
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```

Run all three; `cargo build` alone misses lint and format failures.
