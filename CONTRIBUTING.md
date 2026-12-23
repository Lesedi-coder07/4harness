# Contributing to 4Harness

Thanks for contributing to 4Harness!

## Development Prerequisites

- **Rust** `1.85+` (`rustup update stable`)

## Quick Verification Commands

Before opening a pull request, ensure all checks pass with zero warnings:

```bash
# Format & lint Rust workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Run Rust unit & integration tests
cargo test --workspace
```

## Security Hygiene Rules

- **Never commit real API keys, bearer tokens, `.env` files, or `.db` state files.**
- All provider tests must run hermetically against local mock SSE servers (`127.0.0.1:0`) without requiring live external network access in CI.
- Any new built-in tool must validate workspace path boundaries and include unit tests covering traversal and policy denial cases.
