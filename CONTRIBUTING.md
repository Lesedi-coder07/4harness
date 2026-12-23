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

## Releasing

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and merge to `main`.
2. Tag that commit and push the tag: `git tag v0.1.0 && git push origin v0.1.0`.

The [release workflow](.github/workflows/release.yml) tests and builds each platform, then publishes the binaries, checksums, and `install.sh`. Nothing is published if a platform fails; re-run the failed jobs from the Actions tab. Tags with a hyphen, such as `v0.2.0-beta.1`, are published as prereleases, which the default install command skips.
