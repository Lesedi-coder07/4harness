# 4Harness — System Architecture

## 1. Architectural Decision (ADR-001): Daemon-First Rust Core + TypeScript SDK & MCP

Given the three core product constraints:
1. **Dual Form Factor:** One engine powering both a developer CLI/IDE coding harness and a headless multi-tenant backend runtime.
2. **Dual Deployment Topology:** Developer laptops (macOS, Linux, Windows) **and** self-hosted inside locked-down enterprise customer VPCs.
3. **Dual Extensibility:** Built-in tools/workflows authored internally **and** custom tools, hooks, and workflows authored by enterprise customers.

### Recommended Stack: **Rust Core Engine (`harnessd` / `4harness`) + TypeScript SDK (`@harness/sdk`) + Native MCP**

| Dimension | Why Pure TS / Node+`napi-rs` Struggles Here | Why Pure Rust Struggles Here | How **Rust Core + TS SDK / MCP** Solves Both |
| :--- | :--- | :--- | :--- |
| **Customer VPC InfoSec & Ops** | `300MB–1GB` container images with deep `node_modules` trees trigger enterprise CVE scanners (Wiz, Prisma, Trivy) and struggle with air-gapped npm mirrors. | Passes CISO reviews easily (`~25MB` static `distroless` image, audited `Cargo.lock`). | Core cluster runs as a **single ~25MB zero-dependency Rust container**; optional customer TS workers run in isolated customer namespaces. |
| **Dev Laptop Distribution** | Node/Bun runtime drift, `.node` native addon ABI mismatches, corporate proxy failures during postinstall scripts. | Single static binary (`<5ms` cold start, `brew` / `winget` / MDM push, auto-updater). | **`4harness` ships as one static Rust binary**; Node/Bun is only invoked locally if a project defines `.harness/*.ts` extensions. |
| **Concurrency & Memory** | `100–250MB+` RAM baseline per worker process; GC pauses under heavy repo indexing or high SSE concurrency. | `tokio` multiplexes `1,000+` active streaming sessions in `<150MB` RAM with predictable tail latency. | Rust owns all SSE streaming, state machines, repo indexing, policy checks, and inline DLP scrubbing. |
| **Customer Tool & Workflow DX** | Effortless (`Zod` schemas, npm SaaS SDKs, async/await). | High friction—asking enterprise app teams to compile Rust crates or WIT/WASM plugins kills adoption. | **`@harness/sdk` (TypeScript)** + **MCP** let customers write typed tools (`Zod`), hooks, and workflows in standard TS using any npm SDK. |

> [!IMPORTANT]
> **The "Temporal Pattern" for Agent Harnesses:** Treat the Rust core like Temporal Server or Kubernetes—an ultra-fast, rock-solid compiled state machine and security boundary—while exposing **MCP** and an outbound **TypeScript Worker SDK (`@harness/sdk`)** so application developers get 100% of the TypeScript ecosystem without polluting the core runtime.

---

## 2. High-Level System Topology

One shared Rust core (`harness-core`) compiles into a single binary (`4harness`) that operates in two modes via trait-swappable infrastructure backends:

```mermaid
flowchart TD
    subgraph Clients["Clients & Control Surfaces"]
        CLI["harness CLI / TUI (Local)"]
        IDE["IDE / Editor (ACP Protocol)"]
        API["Enterprise Apps / CI / Webhooks (HTTP + SSE / gRPC)"]
    end

    subgraph Core["Rust Core Binary (harness / harnessd)"]
        RPC["Protocol Layer (Axum HTTP2+SSE / JSON-RPC / ACP)"]
        Loop["Durable Event-Sourced Turn Engine (harness-core)"]
        Policy["Governance Gate (AWS Cedar Policy + Aho-Corasick DLP)"]
        GW["Unified SSE Model Gateway (Anthropic / OpenAI / Bedrock / Vertex / Azure)"]
        NativeTools["Native Fast-Path Tools (ripgrep crates / tree-sitter / fuzzy patch / PTY)"]
        MCPHost["Native MCP Host (stdio & Streamable HTTP + OAuth 2.1 OBO)"]
        Broker["Zero-Trust Egress & Credential Broker"]
    end

    subgraph Ext["Customer & Ecosystem Extensibility"]
        TSWorker["TypeScript Worker (@harness/sdk + Zod Tools / Workflows / Hooks)"]
        MCPServers["Internal & 3rd-Party MCP Servers (TS / Python / Go)"]
    end

    subgraph Infra["Pluggable Backing Infrastructure (Trait-Abstracted)"]
        LaptopInfra["Laptop Mode: SQLite WAL + OS Keychain + Seatbelt / Landlock Sandbox"]
        VPCInfra["VPC Mode: PostgreSQL + Redis/NATS + Vault/KMS + K8s gVisor / Firecracker"]
    end

    CLI --> RPC
    IDE --> RPC
    API --> RPC

    RPC --> Loop
    Loop --> Policy
    Policy --> GW
    Policy --> NativeTools
    Policy --> MCPHost
    Policy --> TSWorker
    MCPHost --> MCPServers

    NativeTools --> Broker
    TSWorker --> Broker
    Loop --> LaptopInfra
    Loop --> VPCInfra
```

---

## 3. Dual-Topology Trait Matrix (Laptop vs. Customer VPC)

To guarantee zero forked business logic between local CLI usage and self-hosted VPC clusters, `harness-core` depends strictly on five async Rust traits:

| Trait Boundary | Dev Laptop Implementation (`4harness` local) | Customer VPC Implementation (`4harness serve --cluster`) |
| :--- | :--- | :--- |
| **`EventStore`** | **SQLite** (WAL mode, embedded migrations, `FTS5` + `sqlite-vec`) stored at `~/.harness/state.db`. | **PostgreSQL 16+** (append-only hash-chained event table, JSONB snapshots, `pgvector`). |
| **`StreamBus`** | In-process `tokio::sync::broadcast` channels + Unix Domain Socket (`~/.harness/daemon.sock`). | **Redis Streams** or **NATS JetStream** (live SSE reconnection across replicas, distributed cancel signals). |
| **`SandboxDriver`** | **macOS:** `sandbox-exec` (Seatbelt profiles) + PTY. **Linux:** `Landlock` + `bubblewrap` user namespaces. **Optional:** local Docker / Apple `container`. | **Kubernetes Sandbox Pods** (`RuntimeClass: gvisor` or `kata`), **Firecracker microVMs**, or dedicated Docker hosts with strict `NetworkPolicy`. |
| **`SecretProvider`** | macOS Keychain / Linux Secret Service / `.env` scoped via OS user permissions. | **HashiCorp Vault**, **AWS Secrets Manager**, **GCP Secret Manager**, or **Kubernetes CSI Secrets** + OIDC OBO token exchange. |
| **`AuditSink`** | Local JSONL structured logs + optional enterprise telemetry forwarder (MDM-configured). | Tamper-evident hash-chained stream exported via **OpenTelemetry / Webhook / S3 Object Lock** to Splunk, Datadog, or Sentinel. |

---

## 4. Core Subsystems Deep Dive

### 4.1 Unified Model Gateway (`harness-providers`): Composing Dialect × Auth × Framing
Do **not** rely on third-party Rust LLM wrapper crates, and do **not** couple wire serialization to cloud hosting (e.g., separate monolithic `OpenAiClient` vs. `AzureClient` vs. `BedrockClient`). In enterprise deployments, **payload dialect**, **authentication/identity**, and **stream framing** are three orthogonal axes composed at runtime over `reqwest` + `rustls`:

1. **`WireDialect` (JSON Payload & Capability Mapping — only 4 dialects to maintain):**
   * `AnthropicMessages` — Reused across Direct Anthropic, **AWS Bedrock** (`InvokeModelWithResponseStream`, stripping `"model"` and setting `"anthropic_version": "bedrock-2023-05-31"`), and **GCP Vertex** (`streamRawPredict`). Preserves extended thinking signatures and injects explicit `cache_control` breakpoints.
   * `OpenAiResponses` / `OpenAiChat` — Reused across Direct OpenAI, **Azure OpenAI / AI Foundry** (mapping logical models to customer deployment URLs + `api-version`), and internal **LiteLLM / vLLM / Kong** gateways.
   * `BedrockConverse` — Unified fallback covering non-Anthropic Bedrock models (Amazon Nova, Llama, DeepSeek, Mistral).
   * `Gemini` — Direct Gemini API + GCP Vertex Gemini endpoints.
2. **`AuthStrategy` (Static Keys on Laptops → Zero-Key Workload Identity in VPCs):**
   * `StaticKey` — Reads from OS Keychain / env / Vault and sets `Authorization: Bearer`, `x-api-key`, or Azure `api-key`.
   * `AwsSigV4` (`aws-sigv4` + `aws-config` credential chain) — Automatically supports `aws sso login` profiles on dev laptops **and** zero-secret **EKS Pod Identity / IRSA / IMDSv2** STS auto-refresh inside AWS VPCs.
   * `AzureEntraId` — Supports static `api-key` **or** auto-refreshing Microsoft Entra ID OAuth2 tokens (`az login` on laptops; **AKS Workload Identity / Managed Identity** in Azure VPCs).
   * `GcpAdc` & `OidcPassthrough` — GCP Workload Identity for Vertex, or employee OIDC JWT passthrough for internal corporate AI gateways attributing cost per user.
3. **`StreamFramer` (Byte Stream → JSON Events):**
   * `SseFramer` (`text/event-stream`) — Used by OpenAI, Azure, Direct Anthropic, Vertex, and internal gateways.
   * `AwsEventStreamFramer` (`application/vnd.amazon.eventstream` via `aws-smithy-eventstream`) — Unwraps Bedrock's binary CRC-framed chunks and feeds the inner JSON straight into `AnthropicMessages` or `BedrockConverse`.

> **Implemented so far:** the two OpenAI dialects, static keys, command-issued tokens, `ca_file`, and mTLS, configured as shown in [`harness.example.toml`](../harness.example.toml). The Anthropic, Bedrock Converse, and Gemini dialects, SigV4, and the profile syntax below are still planned.

#### Logical Model Profiles (Decoupling Agent Code from Cloud Endpoints)
Agents request logical aliases (e.g., `"default"`, `"fast"`) while config maps capabilities separately from custom Azure deployment names or AWS Inference Profile ARNs:

```toml
[models.default]
capabilities = { family = "claude-4-6-sonnet", context_window = 200_000, supports_thinking = true }
route = ["prod-bedrock-east", "prod-bedrock-west"] # Automatic cross-region failover

[endpoints.prod-bedrock-east]
dialect = "anthropic-messages"
framer  = "aws-eventstream"
auth    = { type = "aws-sigv4", region = "us-east-1" } # Uses aws sso locally, IRSA in EKS
target  = "us.anthropic.claude-sonnet-4-6-v1:0"        # Or custom Application Inference Profile ARN

[endpoints.corp-azure-gpt]
dialect = "openai-responses"
framer  = "sse"
auth    = { type = "azure-entra-id" }                  # Or { type = "api-key", secret = "AZURE_KEY" }
base_url = "https://acme-prod.openai.azure.com"
deployment = "acme-sec-approved-gpt5"                  # Custom Azure deployment name != model name
api_version = "2025-04-01-preview"
```

* **Normalized Output & VPC Networking:** Every combination emits identical `TurnStreamEvent` items (`TextDelta`, `ThinkingDelta`, `ToolCallReady`, `CacheUsage`, `CostAttribution`) and honors custom corporate root CAs (`rustls-platform-verifier` + PEM bundles), `HTTPS_PROXY` / `NO_PROXY`, and mTLS.

### 4.2 Event-Sourced Durable Turn Loop & Zero-Socket HITL (`harness-core`)
Every agent turn executes as a deterministic state transition persisted to `EventStore`:

```mermaid
sequenceDiagram
    participant Client as "Client (CLI or API)"
    participant Engine as "Rust Turn Engine"
    participant Store as "EventStore (SQLite or Postgres)"
    participant Cedar as "Cedar Policy & DLP"
    participant Sandbox as "Sandbox / TS Worker"
    participant LLM as "Model Gateway"

    Client->>Engine: Submit Prompt / Resume Session
    Engine->>Store: Append UserMessageReceived
    Engine->>Cedar: Scrub Inbound PII / Secrets
    Engine->>LLM: Stream Compiled Context + Tool Schemas
    LLM-->>Engine: SSE Deltas (Thinking + ToolCall)
    Engine->>Store: Append ModelResponseCompleted
    Engine->>Cedar: Evaluate Policy (Principal, Tool, Args)
    alt Policy == ALLOW
        Engine->>Sandbox: Execute Tool via Credential Broker
        Sandbox-->>Engine: Raw Output
        Engine->>Cedar: Scrub Outbound Secrets / PII
        Engine->>Store: Append ToolResultRecorded
    else Policy == REQUIRE_APPROVAL
        Engine->>Store: Append ApprovalRequested (Snapshot & Park)
        Engine-->>Client: Emit ApprovalRequired Event (Release Worker RAM)
        Note over Client,Engine: Hours or days pass with 0 open sockets or idle RAM
        Client->>Engine: POST Signed Approval (OIDC Identity)
        Engine->>Store: Append ApprovalResolved & Replay From Snapshot
        Engine->>Sandbox: Execute Approved Tool
    end
```

* **Stateless Pause/Resume:** When human-in-the-loop (HITL) approval is required—or a node crashes mid-workflow in Kubernetes—no in-memory coroutine needs to stay alive. Any worker replica rehydrates the session from the latest snapshot + trailing events in `<10ms`.

### 4.3 Three-Tier Extensibility (100% Pure-Rust Core)
Tools and workflows split cleanly across three execution tiers without requiring any Node.js runtime in the repository:

1. **Tier 1 — Built-in Native Rust Tools (`harness-tools`):**
   * Compiled directly into the core binary: `read_file`, `write_file`, `edit_file` (fuzzy diff patcher), `grep_search` (embeds `ripgrep`'s `ignore` + `grep-regex` + `grep-searcher` crates directly), `list_dir`, and sandboxed `bash`.
   * Zero subprocess serialization overhead; handles 500k+ LOC monorepos in milliseconds.
2. **Tier 2 — Native Rust MCP Host (`harness-mcp`):**
   * Speaks MCP `stdio` (laptop child processes) and `Streamable HTTP` (remote VPC services) natively in Rust.
   * Lets enterprise teams plug in any standard MCP server (written in Rust, Python, Go, or TypeScript) with zero custom SDK maintenance.
3. **Tier 3 — Language-Agnostic Outbound Remote Workers (`/v1/workers/*`):**
   * Internal customer microservices in any language register JSON-Schema tools outbound over standard HTTP + SSE (`POST /v1/workers/register`, `GET /v1/workers/:id/tasks`, `POST /v1/workers/tasks/:task_id/complete`).
   * Customer teams run custom domain logic inside their own Kubernetes service account and network boundary without rebuilding or touching `4harness`.

### 4.4 Governance, Policy (`cedar-policy`), & Zero-Trust Credential Broker
* **In-Process AWS Cedar Policy Evaluation:** Embed the official Rust `cedar-policy` crate to enforce fine-grained RBAC/ABAC rules in microseconds before every tool execution, file write, subagent spawn, or MCP call:
  ```cedar
  forbid (
    principal,
    action == Action::"tool:pty_bash",
    resource
  ) when {
    resource.command like "*rm -rf / *" || principal.role == "readonly-analyst"
  };

  permit (
    principal in Group::"prod-oncall",
    action == Action::"tool:kubectl_apply",
    resource
  ) when {
    context.approval_status == "approved" && context.approver != principal
  };
  ```
* **Zero-Trust Egress & Credential Broker (`harness-broker`):**
  * **Rule #1:** Raw API secrets, DB credentials, and cloud tokens **never** enter the LLM prompt, environment variable dumps, or tool arguments.
  * Sandboxes route outbound HTTP through an embedded Rust MITM/forward egress proxy (`harness-broker`) that enforces domain allowlists (preventing prompt-injection data exfiltration!) and injects `Authorization` headers at the network edge only for approved target hosts.
* **Linear-Time Streaming DLP (`aho-corasick` + `regex`):**
  * Scans prompts and tool outputs at multi-GB/s throughput with guaranteed $O(n)$ time complexity (immune to catastrophic backtracking / ReDoS) to redact secrets (AWS keys, PEM blocks, JWTs, high-entropy tokens) and configurable PII patterns before data crosses model boundaries.

---

## 5. Pure-Rust Workspace Layout

```text
harness/
├── Cargo.toml                      # Pure-Rust workspace root
├── crates/
│   ├── harness-proto/              # Canonical event/RPC types & SHA-256 hash-chain primitives
│   ├── harness-core/               # Pure async turn state machine, context compiler, subagents, traits
│   ├── harness-providers/          # Direct SSE adapters (OpenAI/Azure, Anthropic, Gemini, Bedrock, Vertex)
│   ├── harness-policy/             # Policy engine, Aho-Corasick DLP scrubber, hash-chained audit
│   ├── harness-sandbox/            # Seatbelt, Landlock/bwrap, Docker, K8s gVisor/Kata, egress broker
│   ├── harness-tools/              # Native fast-path tools (ripgrep crates, fuzzy edit, sandboxed bash)
│   ├── harness-mcp/                # Planned: Native Rust MCP client & host (stdio + Streamable HTTP)
│   ├── harness-storage/            # SQLite WAL (laptop) + planned PostgreSQL & Redis/NATS (VPC)
│   ├── harness-server/             # Axum HTTP/SSE control plane & outbound remote worker task queue
│   └── harness-cli/                # Single-binary CLI, REPL, and `4harness serve` daemon
├── deploy/                         # Planned: ~25MB distroless Docker + Customer VPC Helm chart
└── evals/                          # Planned: Deterministic trajectory replay & throughput benchmarks
```
