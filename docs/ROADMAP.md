# 4Harness roadmap

4Harness is a local-first coding agent with a single Rust binary. The next milestone is to make it dependable for everyday use in terminals and ACP clients. Cluster deployment and enterprise governance are longer-term work, not prerequisites for that milestone. The order below reflects priorities, not release dates.

## Implemented today

- **Local CLI and editor integration.** One-shot runs, an interactive terminal UI, and an ACP v1 stdio server with streamed replies, tool calls and diffs, approvals, cancellation, session loading, and model and reasoning-effort selection. See [ACP setup](../README.md#use-in-t3-code-zed-and-other-acp-clients-4harness-acp).
- **Model gateway.** OpenAI Chat Completions and Responses streaming, plus named OpenAI-compatible endpoints with configurable authentication, custom CA bundles, and mutual TLS. This is not the same as native Anthropic or cloud-provider API support.
- **Local persistence.** SQLite WAL event storage, session replay, durable pending approvals, and an audit chain verifiable with `4harness sessions verify`.
- **Tools and policy.** Built-in file, search, and shell tools; governed web access; and MCP tools over stdio and Streamable HTTP. macOS Seatbelt provides OS enforcement for shell commands; Linux does not yet have a built-in OS sandbox.
- **Single-instance daemon.** HTTP + SSE APIs for sessions, turns, approvals, cancellation, and remote tool workers. Clients can reconnect to a streamed turn on the same daemon. Authentication uses a shared daemon token, not per-user or per-tenant identities.
- **Build and release automation.** CI runs formatting, linting, and tests on macOS and Linux. The tagged release workflow builds and smoke-tests binaries for Intel and Arm on both platforms.

## Next: reliable day-to-day use

1. **Recover from unavailable ACP model selections.** Refresh choices when discovery fails or the advertised list becomes stale. Make it clear how to select another model when the requested one is unavailable. Add a process-level regression test that exercises initialization, discovery failure, model selection, and a successful prompt through `4harness acp` against a local test endpoint.
2. **Bound context in long sessions.** Today each model step reconstructs the conversation from the full stored history. Budget requests before sending them, accounting for tool schemas and reserving room for the response. Compact older turns without rewriting the audit log or splitting tool-call/result pairs. Verify that a long session stays within budget after a restart.
3. **Enforce shell isolation on Linux.** Add OS-enforced filesystem and network isolation, report the effective guarantees in `4harness doctor`, and fail closed when isolation is required but unavailable. This is the first priority for unattended Linux use. Until then, rely on an external isolation boundary; approval policy is not a substitute for one.

## Partially implemented

| Area | What works | What remains |
| :--- | :--- | :--- |
| Sessions and streaming | Stored history, approval resume, and reconnect to a live turn on one daemon | Snapshotting, transcript search, and a defined recovery path if a daemon dies mid-turn |
| ACP | Text conversations, tool updates, approvals, cancellations, and session loading | Model recovery described above; image and audio prompts |
| MCP | Tool discovery, namespacing, per-tool approval rules, timeouts, and reconnect | Browser OAuth, resources, prompts, and live tool-list updates |
| Browser UI | The current source tree includes a loopback-only `4harness gui` with live turns, approvals, and session history | Verify the packaged binary and document which release includes it |
| Governance | Local policies, approvals, credential redaction, and audit verification | Per-user identities and roles, policy dry runs, and external audit export |

## Longer term: not started

- **TypeScript SDK and stable extension contracts.** Generate typed clients and schemas from versioned wire contracts; add tool, hook, and workflow APIs on top of the existing remote tool worker interface.
- **Cross-replica execution.** Add a shared event store (for example, PostgreSQL), session leases, and a shared stream bus so turns and pending approvals can resume across replicas. Ship container and Helm packaging once failover and isolation are tested.
- **Enterprise identity and controls.** Add SSO and tenant authorization, a policy engine with dry-run support, and per-sandbox egress controls. Treat the current shared-token daemon as single-trust-domain infrastructure until those boundaries exist.
- **Larger workflows and measurable reliability.** Add scoped subagents, token and cost budgets, operational tracing, and record/replay evaluations for task completion, policy compliance, latency, and token use.

See the [README](../README.md) for current commands, the [security policy](../SECURITY.md) for trust boundaries and known limits, and [architecture](ARCHITECTURE.md) for the broader design.
