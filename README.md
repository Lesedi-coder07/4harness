# 4Harness

**A local-first coding agent for the terminal, ACP editors, and self-hosted workflows.**

4Harness packages its Rust runtime into one binary (`4harness`). Run a one-shot task, open the terminal UI, connect T3 Code or Zed over ACP, or run a single-instance HTTP + SSE daemon. Sessions are stored in SQLite and can be replayed and audited.

**Platform and deployment limits:** Shell isolation is OS-enforced on macOS with Seatbelt. Linux does not have a built-in OS sandbox; use an external isolation boundary for untrusted or unattended workloads. The daemon uses a shared token, not per-user or per-tenant authorization. See the [security policy](SECURITY.md) and [roadmap](docs/ROADMAP.md) for what’s supported and what’s next.

---

## Highlights

- **Zero-Ceremony OpenAI Platform Support:** Export `OPENAI_API_KEY` from [platform.openai.com](https://platform.openai.com/api-keys) and run immediately. Supports both OpenAI **Chat Completions (`/v1/chat/completions`)** and **Responses (`/v1/responses`)** streaming SSE dialects.
- **Private Cloud and Self-Hosted Models:** Named endpoints for Azure OpenAI, Amazon Bedrock, Google Vertex AI, vLLM, Ollama, and internal gateways, with short-lived tokens, private certificate authorities, and mutual TLS. See [Private Cloud and Self-Hosted Models](#private-cloud-and-self-hosted-models).
- **Six built-in tools:** File and search tools run in-process; `bash` runs shell commands.
  | Tool | Implementation |
  | :--- | :--- |
  | `grep_search` | Embeds `ripgrep`'s `ignore` + `grep-regex` + `grep-searcher` crates directly in-process |
  | `list_dir` | `.gitignore`-aware directory explorer with depth & size summaries |
  | `read_file` | Line-numbered UTF-8 slice reader (`start_line`..`end_line`) with binary file protection |
  | `write_file` | Workspace-confined atomic writer with unified diff preview |
  | `edit_file` | Exact + whitespace-normalized fuzzy block patcher with colored unified diffs |
  | `bash` | Shell runner with timeouts, credential env filtering, and Seatbelt isolation on macOS |
- **Governed Web Access:** `web_fetch` reads one page as Markdown and `web_search` finds pages with citations. See [Web Access](#web-access).
- **MCP Servers:** Use tools from any stdio or Streamable HTTP server, behind the same approvals and audit log. See [MCP Servers](#mcp-servers).
- **Local security controls:**
  - **Child Env Secret Stripping:** `OPENAI_API_KEY`, `AWS_SECRET_ACCESS_KEY`, `GITHUB_TOKEN`, and `*_API_KEY` / `*_SECRET` variables are filtered from `bash` subprocess environments. This does not cover arbitrary secrets or credentials stored in files.
  - **Credential redaction:** Filters recognizable credential formats in tool output and persisted events; it does not detect arbitrary private text.
  - **OS Kernel Sandboxing:** Dynamic macOS Seatbelt (`sandbox-exec`) profile restricts filesystem writes strictly to the workspace + temp directories and denies reads to `~/.ssh`, `~/.gnupg`, `~/.config/harness`, and the AWS, Azure, and Google Cloud credential directories.
  - **Stateless Human-in-the-Loop (HITL) Gates:** Shell commands ask unless they are known to be read-only, and turns pause cleanly without holding open sockets until approved. See [Approvals](#approvals).
  - **SHA-256 Hash-Chained Audit Trail:** Every session event in SQLite WAL is cryptographically linked (`prev_hash` → `event_hash`) and verifiable via `4harness sessions verify <id>`.
- **Language-Agnostic HTTP + SSE Control Plane & Worker Queue (`4harness serve`):** Any internal service (Rust, Python, Go, TypeScript, `curl`) can create sessions, stream SSE turns, resolve HITL approvals, or attach remote tool workers over plain HTTP + JSON + SSE.

---

## Quickstart

### 1. Install the `4harness` Command

```bash
curl -fsSL https://github.com/Lesedi-coder07/4harness/releases/latest/download/install.sh | sh
```

You do not need Rust. This downloads the release binary for macOS (Apple Silicon or Intel) or Linux (x86_64 or arm64), checks its SHA-256 checksum, and installs it to `~/.local/bin`. It also creates a global config file at `~/.config/harness/.env` (override with `$HARNESS_HOME`). Run it again to update. If no release is available for your platform, install from source as shown below.

| Setting | Effect |
| :--- | :--- |
| `HARNESS_VERSION=v0.1.0` | Install a specific release |
| `HARNESS_INSTALL_DIR=/path` | Install somewhere other than `~/.local/bin` |
| `HARNESS_DOWNLOAD_URL=https://...` | Download from an internal mirror of the release files |

Set these on `sh`, not `curl`: `curl ... | HARNESS_VERSION=v0.1.0 sh`.

From a checkout, `./install.sh --from-source` builds with Rust instead, and `./install.sh --uninstall` removes the binary.

### 2. Configure Your OpenAI API Key

Set `OPENAI_API_KEY` in `~/.config/harness/.env` (works everywhere), or:

```bash
export OPENAI_API_KEY="sk-proj-..."
# Or put a project-specific `.env` in your working directory
```

Precedence: shell environment > project `.env` > `~/.config/harness/.env`.

`OPENAI_BASE_URL` is ignored in a project `.env`, because a cloned repository could use it to send your API key to another server. To use a gateway, set it in your shell or `~/.config/harness/.env`, or pass `--base-url`.

Verify your environment, OS sandbox driver, and SQLite WAL store:

```bash
4harness doctor
```

### 3. Run One-Shot or the Terminal UI

```bash
# One-shot streaming agent run against the current repository
4harness "Inspect the Rust workspace crates and summarize how policy redaction works"

# Or launch the interactive terminal UI (plain `4harness` does the same)
4harness chat

# Choose a specific model or reasoning effort tier (/v1/responses is selected automatically on OpenAI)
4harness --model gpt-6.2-sol --reasoning-effort high "Find all trait definitions using grep_search"
```

The terminal UI draws each turn along one vertical line: the gutter names who acted (`you`, `4h`, `read`, `edit`, `run`, `gate`), and a strip above the prompt shows whether it is ready, busy, or waiting at a gate. Gated actions wait for `y` (once), `a` (the same tool and reason, this session), or `n`. Your normal terminal scrollback is kept. Type `/` for the command menu (`/model`, `/effort`, `/key`, `/tools`, `/verify`, `/events`, `/session`, `/new`, `/quit`). `/model` opens a model selector (type to filter, ↑/↓, enter), and `/model <name>` switches directly. On OpenAI's public API the selector lists only the newest model of each mainline tier (Astra, Sol, Terra, Luna); other endpoints list everything they serve. `esc` stops a turn, and `alt+enter` inserts a newline. Use `--plain` for the line-based REPL, which is also used when input or output is not a terminal.

---

### Prefer a Window to a Terminal?

The current source tree includes a browser UI. If your installed binary does not have `gui`, build from source.

```bash
cd your-project
4harness gui
```

This opens the same agent in your browser: live replies and tool calls, approvals, diffs, a list of past sessions, and the audit log with one-click verification. Type `/` to see the available commands. Several sessions can run at once, and a turn keeps going if you reload or close the page. Stop the program with ctrl+c.

The page is built into the binary, loads nothing from the internet, and is served on `127.0.0.1` only (port 4801, or `--port`). You sign in with a one-time link; press enter in the terminal for another. With `--no-open`, the link is only printed.

---

## Private Cloud and Self-Hosted Models

Any server with an OpenAI-compatible API (`/chat/completions` or `/responses`) can run the agent. Name your servers in `~/.config/harness/config.toml`:

```toml
default_endpoint = "ollama"

[endpoints.ollama]
base_url = "http://localhost:11434/v1"
model = "qwen3-coder"

[endpoints.azure]
base_url = "https://YOUR-RESOURCE.openai.azure.com/openai/v1"
model = "your-deployment"
dialect = "openai-responses"
auth = { type = "header_env", header = "api-key", env = "AZURE_OPENAI_API_KEY" }
```

```bash
4harness --endpoint azure doctor   # checks connectivity and model discovery for this endpoint
4harness --endpoint azure          # or set HARNESS_ENDPOINT
4harness --endpoint openai         # OpenAI is always available
```

[`harness.example.toml`](harness.example.toml) has entries for Ollama, vLLM, Azure (API key or Entra ID), Bedrock, Vertex AI, and gateways.

| Setting | Meaning |
| :--- | :--- |
| `base_url` | Required. The part of the URL before `/chat/completions` or `/responses` |
| `model` | Model or deployment name. `--model` overrides it; `HARNESS_MODEL` applies only if it is missing |
| `dialect` | `openai-chat` or `openai-responses`. Without it, OpenAI reasoning model names such as `gpt-5` use Responses and the rest use Chat |
| `auth` | `none` (default), `bearer_env`, `header_env`, or `command` |
| `ca_file` | PEM bundle for a private certificate authority. The operating system's certificate store is not used |
| `client_cert_file`, `client_key_file` | PEM client certificate and key for mutual TLS |
| `read_timeout_secs` | Longest wait for the next data from the server (default 120). Raise it for slow model loads |
| `api_version` | Azure's `api-version`, only for its older non-`v1` URLs |

`command` runs a program that prints a token, such as `az`, `gcloud`, or `cat` on a mounted secret. The token is reused for `ttl_secs` (default 300) and fetched again if the server rejects it.

Things to know:

- **Where prompts go:** prompts are sent only to the selected endpoint. `web_search` is removed unless the endpoint is OpenAI's own API. `web_fetch` can still read public pages; use `--web off` to remove it.
- **Your OpenAI key** is never sent to a configured endpoint unless that endpoint names `OPENAI_API_KEY`.
- **The config file is yours only.** It is never read from a project, and a project's `.env` cannot choose an endpoint or set a proxy.
- **Ollama** defaults to a 4k context on machines with under 24 GiB of VRAM, which is too small for an agent. Its documentation recommends at least 64000: `OLLAMA_CONTEXT_LENGTH=64000 ollama serve`.
- **vLLM** needs `--enable-auto-tool-choice` and the `--tool-call-parser` for your model, or it cannot call tools.
- **Bedrock's** runtime endpoint and Vertex may have no model list, so type names with `/model <name>`. Bedrock's Converse and SigV4 signing are not supported; use a Bedrock API key.

---

## Web Access

The agent can read current documentation with two tools:

- `web_fetch` downloads one public HTTPS page and returns it as Markdown, in chunks for long pages. It does not run JavaScript.
- `web_search` asks OpenAI's hosted search in a separate request that contains only the query. OpenAI bills these searches, and their tokens are shown in the tool result, not in the session total. The tool is available only when using OpenAI's own API.

Common documentation sites (docs.rs, MDN, GitHub, docs.python.org, and others) need no approval. Other domains ask first.

With macOS Seatbelt, `bash` runs without network access unless it is requested and permitted by policy. In `serve`, network requests are denied by default; use `--bash-network ask` to require approval or `--bash-network allow` to permit them. Without Seatbelt, only recognizable network commands are gated. Use an external sandbox or firewall for enforced restrictions.

| Flag | Environment variable | Effect |
| :--- | :--- | :--- |
| `--web on\|off` | `HARNESS_WEB` | Enable or remove both web tools |
| `--web-allow DOMAIN` | `HARNESS_WEB_ALLOW` | Fetch from more domains without asking |
| `--web-block DOMAIN` | `HARNESS_WEB_BLOCK` | Never fetch or list these domains |
| `--web-unlisted allow\|ask\|deny` | `HARNESS_WEB_UNLISTED` | Handling of domains on no list (default `ask`) |
| `--web-private-host HOST[:PORT]` | `HARNESS_WEB_PRIVATE_HOSTS` | Allow an internal host at a private address |
| `--bash-network allow\|ask\|deny` | `HARNESS_BASH_NETWORK` | Network access for `bash` commands that request it |
| `--search-model MODEL` | `HARNESS_SEARCH_MODEL` | Model that runs searches (default: `--model`) |

Lists are comma-separated, and domains include their subdomains. Set these in your shell or `~/.config/harness/.env`: except for `HARNESS_SEARCH_MODEL`, they are ignored in a project's `.env`, so a cloned repository cannot loosen them. `--yes` also approves network requests.

---

## Approvals

`bash` commands ask before they run, except plain read-only ones inside the workspace, such as `ls`, `grep`, `cat src/main.rs | head`, and `git diff`. Anything the checker cannot read with certainty, such as `$(...)`, redirection to a file, or a script, also asks.

To let your project's usual commands through, name their prefixes:

```bash
4harness --bash-allow "cargo test,cargo clippy"   # or set HARNESS_BASH_ALLOW
```

A prefix covers everything that starts with it, and `cargo test` runs whatever code is in the tests. Riskier commands such as `rm -rf`, `git push --force`, and `terraform destroy` ask even when a prefix matches. `HARNESS_BASH_ALLOW` is ignored in a project's `.env`.

[MCP tools](#mcp-servers) ask too, unless you list them in `allow_tools`.

Tools cannot read or write secret `.env` files (`.env.example` is fine). On macOS the sandbox enforces this for every command, so a program that loads `.env` itself fails when the agent runs it.

---

## MCP Servers

4Harness can use the tools of [Model Context Protocol](https://modelcontextprotocol.io) servers. Add them to `~/.config/harness/config.toml`:

```toml
[mcp_servers.files]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "{workspace}"]
allow_tools = ["read_text_file", "list_directory"]

[mcp_servers.github]
url = "https://api.githubcopilot.com/mcp/"
auth = { type = "bearer_env", env = "GITHUB_PAT" }
tools = ["search_code", "issue_read", "list_issues"]
```

```bash
4harness mcp        # connects to every server and lists its tools
4harness --mcp off  # runs without any servers
```

The model sees each tool as `mcp__<server>__<tool>`.

| Setting | Meaning |
| :--- | :--- |
| `command`, `args` | Program to start. It speaks MCP on stdin and stdout. `{workspace}` in `args` or `cwd` is the directory 4Harness works in |
| `env_vars` | Names of your environment variables to pass on, such as API keys |
| `env` | Variables to set, with their values |
| `cwd` | Where the program runs (default: the directory of `config.toml`) |
| `url` | Streamable HTTP address, instead of `command` |
| `auth`, `headers` | Credentials, as for [endpoints](#private-cloud-and-self-hosted-models), and extra headers |
| `tools` | Offers only these tools. Every tool's description is sent to the model with each request, so this saves tokens |
| `allow_tools` | Tools that run without asking. `["*"]` allows all of them |
| `startup_timeout_secs`, `tool_timeout_secs` | Defaults: 30 and 120 |

Things to know:

- **Every call asks first** unless the tool is in `allow_tools`. What a server says about its own tools, such as being read-only, does not change that. A call whose arguments contain a recognizable credential always asks.
- **Servers run outside the sandbox**, with your permissions, so only add ones you trust. They do not inherit secrets or anything a project's `.env` sets.
- **Servers are never read from a project**, so a cloned repository cannot start a program. `.mcp.json` files are ignored.
- **A server that fails to start** is reported and skipped. One that stops later is started again at the next call.
- **Not supported yet:** browser (OAuth) logins, resources, prompts, images in results, the older HTTP+SSE transport, and tool lists that change while 4Harness runs.

---

## Use in T3 Code, Zed, and Other ACP Clients (`4harness acp`)

`4harness acp` speaks the [Agent Client Protocol](https://agentclientprotocol.com) (v1) on stdin and stdout. The client starts it, so do not run it yourself.

In T3 Code, open **Settings → Providers → Add provider → Show more → Local ACP command** (menu names may differ between versions):

| Field | Value |
| :--- | :--- |
| Command | The full path that `which 4harness` prints |
| Arguments | `acp`, then any flags, one per row, such as `--endpoint` and `azure` |

In Zed's `settings.json`:

```json
{ "agent_servers": { "4Harness": { "type": "custom", "command": "4harness", "args": ["acp"] } } }
```

Put your API key in `~/.config/harness/.env`, because apps often start without your shell's environment.

- **Works:** streamed replies and reasoning, tool calls with diffs, approvals, stopping a turn, resuming threads, MCP servers from the client, and choosing the model and reasoning effort.
- **Approvals** follow [the same rules](#approvals) as the terminal. Edits inside the workspace do not ask, even if the client has a stricter mode. A client's full-access mode may approve requests for you.
- **MCP servers** from the client are added to [your own](#mcp-servers). If both have the same name, yours is used.
- **If a model is rejected or the picker is missing choices:** confirm the selected endpoint and model ID. Set `--model` to a model the endpoint serves (for example, ACP command arguments `acp`, `--model`, `your-model-id`) and start a new session. When discovery fails, ACP offers only the current model. For named endpoints, `4harness --endpoint NAME doctor` can help diagnose discovery.
- **Not supported yet:** image or audio prompts.
- Sessions are stored with the project's others, so `4harness sessions verify <id>` covers them. The client chooses the workspace, so `--workspace` has no effect.

---

## Headless HTTP + SSE Daemon (`4harness serve`)

Start the daemon:

```bash
4harness serve --bind 127.0.0.1:4800
```

Every `/v1` request needs the daemon's token. It is generated on first start in `~/.config/harness/serve-token`; set `HARNESS_SERVER_TOKEN` to choose your own. Anyone with the token can run the agent and approve its actions, so treat it like a password. Keep it within a single trust boundary. The daemon speaks plain HTTP: put TLS in front of it before you use it across a network.

Create a session and stream live SSE events from any client or `curl`:

```bash
AUTH="authorization: Bearer $(cat ~/.config/harness/serve-token)"

SID=$(curl -s -X POST http://127.0.0.1:4800/v1/sessions \
  -H "$AUTH" -H "content-type: application/json" -d '{}' \
  | python3 -c "import sys,json; print(json.load(sys.stdin)['session_id'])")

curl -N -X POST "http://127.0.0.1:4800/v1/sessions/$SID/turns/stream" \
  -H "$AUTH" -H "content-type: application/json" \
  -d '{"prompt":"Summarize the workspace crate boundaries"}'

# Cryptographically verify the session's SHA-256 audit chain
curl -s -H "$AUTH" "http://127.0.0.1:4800/v1/sessions/$SID/verify"
```

Turns run in the daemon, not in the request that started them, so a client can leave and come back:

| Request | What it does |
| :--- | :--- |
| `POST /v1/sessions/:id/turns/stream` | Starts a turn and streams its events |
| `POST /v1/sessions/:id/approvals/:approval_id/stream` | Approves or rejects a gated action (`{"approved": true, "approver": "you"}`) and streams the rest of the turn |
| `GET /v1/sessions/:id/stream` | Follows the running turn, whoever started it. Works with a browser's `EventSource` |
| `POST /v1/sessions/:id/cancel` | Stops the running turn and its command. The session is free when it answers, and the log records who stopped it |
| `GET /v1/sessions/:id/approvals` | What is waiting for a decision, with the exact arguments |
| `PUT /v1/sessions/:id/model` | Changes the session's model (`{"model": "..."}`) between turns |
| `GET /v1/models`, `PUT /v1/reasoning-effort`, `PUT /v1/key` | List models, and set the effort or API key for the whole daemon until it stops |

- The first event of `GET .../stream` is `attached`. Its `events_before` is how long the session's stored log was when the turn started; the turn is then replayed from its beginning. With a `Last-Event-ID` header, you get only what you missed, up to a minute after the turn ends. `204 No Content` means nothing is running: read `/v1/sessions/:id/events` for the outcome.
- `POST .../turns` and `POST .../approvals/:approval_id` wait and answer with the outcome instead. Their turn stops if the client disconnects.
- For a browser, `POST /v1/login-links` returns the path of a sign-in link that works once, within two minutes. Opening it shows the [graphical interface](#prefer-a-window-to-a-terminal) and sets a 12-hour cookie for everything except worker routes and making new links; `POST /v1/logout` ends it. Restarting the daemon signs everyone out.
- A session's `workspace_root` must be inside the daemon's `--workspace`.
- A session runs one turn at a time. A second one gets `409 Conflict`.
- A worker cannot register a tool name that is already taken. A worker that registers again under the same `worker_name` replaces its own tools.
- `/health` needs no token. `/v1/info` has the model, sandbox, and tool count.

---

## Workspace Architecture

```text
harness/
├── crates/
│   ├── harness-proto/      # Wire schemas & SHA-256 event hash-chain primitives
│   ├── harness-providers/  # Compositional Model Gateway (Dialect × Auth × SSE Framer)
│   ├── harness-policy/     # Aho-Corasick + Regex DLP redactor & governance PolicyEngine
│   ├── harness-sandbox/    # macOS Seatbelt and credential-filtered process runner
│   ├── harness-tools/      # 6 native Rust tools (embedded ripgrep, fuzzy patcher, bash)
│   ├── harness-web/        # `web_fetch` & `web_search` with SSRF protection
│   ├── harness-mcp/        # MCP client for stdio & Streamable HTTP servers
│   ├── harness-storage/    # SQLite WAL append-only event store & history projector
│   ├── harness-core/       # Parallel async turn engine & stateless HITL pause/resume
│   ├── harness-server/     # Axum HTTP/SSE control plane & outbound remote worker queue
│   └── harness-cli/        # Single-binary CLI, terminal UI, `4harness serve`, and `4harness acp`
└── docs/
    ├── ARCHITECTURE.md     # Full Laptop + Customer VPC system design
    └── ROADMAP.md          # Current status, next milestones, and longer-term work
```

---

## Running Tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

---

## Documentation & License

- [System Architecture](docs/ARCHITECTURE.md)
- [Roadmap: ACP model recovery, bounded context, and Linux shell isolation](docs/ROADMAP.md#next-reliable-day-to-day-use)
- [Security Policy](SECURITY.md)
- [Contributing Guide](CONTRIBUTING.md)
- Licensed under [Apache-2.0](LICENSE).
