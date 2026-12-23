# Security Policy

## Security Model & Guarantees

4Harness is designed as a security-first enterprise agent runtime:

1. **Zero Secret Leakage to Child Subprocesses:** Known LLM, cloud, and SCM credentials (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `AWS_SECRET_ACCESS_KEY`, `AZURE_OPENAI_API_KEY`, `GITHUB_TOKEN`, etc.) are automatically stripped from child tool subprocess environments (`bash`).
2. **Linear-Time Streaming DLP Redaction:** All tool outputs and persisted events pass through an `O(n)` `aho-corasick` + `regex` redaction pipeline before crossing external model boundaries.
3. **Workspace Write Containment:** Built-in filesystem tools enforce canonicalized workspace root containment, and macOS Seatbelt / Linux `bwrap` drivers apply OS-level write isolation and sensitive-directory (`~/.ssh`, `~/.aws`, `~/.gnupg`) read denial.
4. **Tamper-Evident Hash-Chained Audit Log:** Every session event persisted to SQLite/Postgres includes a SHA-256 cryptographic link (`prev_hash` -> `event_hash`) verifiable via `4harness sessions verify <session-id>`.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities, sandbox escapes, or secret-redaction bypasses.

Instead, use GitHub's **Private Vulnerability Reporting** ("Report a vulnerability" under the repository's **Security** tab) so we can coordinate a fix and advisory before disclosure.
