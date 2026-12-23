# Security Policy

## Security Model & Guarantees

4Harness is designed as a security-first enterprise agent runtime:

1. **Zero Secret Leakage to Child Subprocesses:** Known LLM, cloud, and SCM credentials (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `AWS_SECRET_ACCESS_KEY`, `AZURE_OPENAI_API_KEY`, `GITHUB_TOKEN`, etc.), and any key variable named in `config.toml`, are automatically stripped from child tool subprocess environments (`bash`).
2. **Linear-Time Streaming DLP Redaction:** All tool outputs and persisted events pass through an `O(n)` `aho-corasick` + `regex` redaction pipeline before crossing external model boundaries.
3. **Workspace Write Containment:** Built-in filesystem tools enforce canonicalized workspace root containment, and macOS Seatbelt / Linux `bwrap` drivers apply OS-level write isolation and sensitive-directory read denial (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.config/gcloud`, `~/.config/harness`; macOS only).
4. **Tamper-Evident Hash-Chained Audit Log:** Every session event persisted to SQLite/Postgres includes a SHA-256 cryptographic link (`prev_hash` -> `event_hash`) verifiable via `4harness sessions verify <session-id>`.
5. **Project Files Cannot Redirect Your Prompts or API Key:** Endpoint, base URL, proxy, and network policy settings are ignored in a project `.env`. They are read only from the shell, command-line flags, or the global config files. Token commands run outside the workspace and without any variable that a project set.
6. **Credentials Stay With Their Endpoint:** Model requests do not follow redirects. Encrypted reasoning and signatures from one endpoint are never sent to another.
7. **Governed Network Access:**
   - `web_fetch` checks the URL and every redirect against domain rules, and refuses hosts that resolve to private, loopback, or cloud metadata addresses. The check happens inside the HTTP client's resolver, so DNS rebinding cannot bypass it.
   - Web requests are GET only, carry no cookies or credentials, and are refused if they contain a recognizable secret.
   - On macOS, `bash` commands have no network access unless an operator approves it.

### Known Limits

- Resuming a session with a different `--endpoint` sends that session's conversation to the new endpoint.
- An `http://` endpoint sends prompts and credentials unencrypted. `4harness doctor` warns about it.
- A client key stored outside the read-denied directories above can be read by `bash` commands.
- Web pages can contain prompt injection. Page text is labeled as untrusted, but that is guidance for the model, not a boundary. The network, approval, and filesystem rules are the boundary.
- Secret detection matches known credential formats. It does not catch arbitrary private text or re-encoded secrets.
- Once a `bash` command is approved for network access, it can reach any host. Per-domain filtering for `bash` needs the planned egress proxy.
- Without Seatbelt, `bash` network access is gated only by recognizing common commands. Enforce it with container or firewall rules.
- `web_fetch` ignores `HTTPS_PROXY`, because a proxy would resolve hostnames outside the checks above.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities, sandbox escapes, or secret-redaction bypasses.

Instead, use GitHub's **Private Vulnerability Reporting** ("Report a vulnerability" under the repository's **Security** tab) so we can coordinate a fix and advisory before disclosure.
