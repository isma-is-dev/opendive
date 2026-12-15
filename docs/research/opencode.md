# OpenCode integration research

Research date: 2026-12-15. Scope: how OpenCode Companion (Rust/Tauri) can discover, drive and observe an OpenCode server as its coding engine, plus the surrounding CLI, SDK and config surface.

## Verification legend

- **[V-local]** — observed on the local `opencode v2.4.1` binary, or on a throwaway `opencode serve` started for this research (stopped afterwards).
- **[V-spec]** — read from the public OpenAPI 3.1 spec downloaded from `https://opencode.ai/docs/openapi.json` on 2026-12-15 (title `opencode HttpApi`, 215 operations). Treat as the contract for V2; compare against the spec served by the installed server at runtime.
- **[V-docs]** — read on 2026-12-15 from the `.md` versions of the V2 docs under `https://opencode.ai/docs/...`.
- **[V-reg]** — npm registry / crates.io metadata fetched 2026-12-15.
- **[V-rune]** — read in the official `anomalyco/opencode-rune` repository at commit `d81fc4ced9c1d5924317f2791434ddc5f1c03a20` (2026-12-15).
- **[Inferred]** — engineering conclusion from the above, not a documented guarantee.
- **[Unverified]** — could not be checked; confirm before relying on it.

## Versions

- Local CLI: `opencode v2.4.1`, installed through pnpm global `@opencode/cli@2.4.1` **[V-local]**.
- Public packages and docs changelog are ahead: npm latest is `2.5.1`, published 2026-12-09 for `@opencode/cli`, `@opencode/client`, `@opencode/sdk`, `@opencode/ai`, `@opencode/plugin`, `@opencode/schema`, `@opencode/core`, `@opencode/server` (all MIT) **[V-reg]**. The latest changelog entries seen on the docs site are v2.5.x (2026-12-09) **[V-docs]**.
- Do not assume 2.4.1 and 2.5.1 expose an identical endpoint set or event union. Probe `GET /api/info` (`version`) and read the running server's `GET /openapi.json` at startup **[Inferred]**.
- OpenCode V2 is a different server API from V1. V1 routes such as `/session`, `/event`, `/config` are not the V2 surface; V2 serves `/api/...` plus `/auth/connect/{code}` **[V-spec]**. Legacy JS packages are `@opencode-ai/sdk` and `@opencode-ai/plugin`, last published 1.19.6 on 2026-11-17 **[V-reg]**; V2 uses `@opencode/client`, `@opencode/sdk` and `@opencode/plugin`.

## CLI surface (verified on local v2.4.1)

`opencode --help` **[V-local]**:

- Usage: `opencode <subcommand> [flags] [<directory>]` (optional `directory`).
- Flags: `--standalone` (private server instead of the background service), `--server string` (connect to a server URL), `--auto` (auto-approve non-denied permissions), `--continue, -c`, `--session, -s string`, `--prompt string`.
- Global flags: `--help, -h`, `--version, -v`, `--wizard`, `--completions <bash|zsh|fish|powershell|sh|pwsh>`, `--log-level <all|trace|debug|info|warn|warning|error|fatal|none>`, `--print-logs`.
- Subcommands: `upgrade, update`, `uninstall`, `acp`, `api`, `debug`, `auth`, `mcp`, `plugin`, `models`, `stats`, `mini`, `run`, `session`, `service`, `reload`, `machine`, `pair`, `serve`.

`opencode serve --help` **[V-local]**:

- Description: `Start the v2 API and web server`. Usage: `opencode serve [flags]`.
- Flags: `--hostname string`, `--port integer`, `--cors string` (`Additional allowed CORS origin (repeat for multiple origins)`), `--service`, `--stdio`; plus the global flags above. The help text gives no description for `--service` or `--stdio`. `--service` is the registration mode used by `Service.ensure()` (which starts `opencode serve --service`) **[V-docs]**; what `--stdio` does is **[Unverified]**.

Other subcommands verified from local help: `opencode api [flags] <operation | method path...>` (`--data/-d`, `--header/-H`, `--param key=value`, `--standalone`, `--server`); `opencode run` (`-c`, `-s`, `--fork`, `-w/--worktree`, `-m/--model provider/model#variant`, `--agent`, `--format default|json`, `-f/--file`, `--title`, `--thinking`, `--auto`); `opencode session` (`list`, `delete`, `export`, `import`); `opencode service` (`start`, `restart`, `status`, `stop`, `get`, `set`, `unset`); `opencode auth` (`list`, `login`, `logout`, `export`, `import`, `switch`); `opencode mcp` (`list`, `add`, `auth`, `logout`); `opencode plugin` (`list`, `add`, `check`, `update`, `remove`); `opencode models`; `opencode acp`; `opencode debug` (`agents`, `config`, `heap-dump`, `paths`); `opencode pair` (`--url`, `--remote`, `--yes/-y`) **[V-local]**.

`opencode debug paths` on local Windows resolved config to `<home>\.config\opencode`, data to `<home>\.local\share\opencode`, and the database to `<home>\.local\share\opencode\opencode.db` (also cache, state, tmp) **[V-local]**.

## Starting, authenticating and discovering a server

- **Standalone:** `opencode serve --hostname 127.0.0.1 --port 4096` runs the same server in the foreground. Binding to loopback and choosing a free port works **[V-docs]** and was exercised locally on a temporary port **[V-local]**. Docs examples use 4096; default background-service ports are 49374 on macOS/Linux/WSL and 28894 on Windows **[V-docs]**.
- **Background service:** managed by `opencode service start|stop|status|restart|get|set|unset`. `opencode service set hostname|port|password|cors|env ...` changes it; restart/start to apply. `opencode service status` prints its URL **[V-docs]**.
- **Password:** set `OPENCODE_PASSWORD` to fix the password for `opencode serve`; otherwise a generated password is printed at startup and changes on each start. V2 uses `OPENCODE_PASSWORD`; legacy `OPENCODE_SERVER_PASSWORD` is still accepted. `opencode service set password` only affects the managed service **[V-docs]**, `[V-local]`.
- **HTTP auth:** HTTP Basic with username always `opencode` and the password as secret: `Authorization: Basic base64("opencode:<password>")` **[V-docs]**, **[V-local]**. `OPENCODE_SERVER_USERNAME` is no longer supported in V2 **[V-docs]**. Locally, an unauthenticated `GET /api/info` returned 401 with body `{"_tag":"UnauthorizedError","message":"Authentication required"}` **[V-local]**.
- **Paired links:** `opencode pair` prints single-use links that expire in 5 minutes. Opening in a browser sets a session cookie (400 days) and redirects to the web UI; a JSON client redeeming `GET /auth/connect/{code}` with `Accept: application/json` receives `{"token": "<session token>"}` and uses that token as the Basic password. Changing the server password revokes paired sessions. `POST /api/pair` creates a code (`{code, expires_in}`) **[V-docs]**, **[V-spec]**, **[V-rune]**.
- **Local service discovery:** `@opencode/client/service` exposes `Service.discover()`, `Service.ensure()`, `Service.stop()`, `Service.headers(endpoint)`; `ensure()` optionally takes `{file, version, command, onStart}` and defaults to the standard registration file and `opencode serve --service` **[V-docs]**.
- **Registration file layout (from the official Rune client, which cites `@opencode/client` `service-probe.ts`):** `<state>/opencode/service.json` containing `url` and `password`, where `<state>` is `XDG_STATE_HOME` or `<home>/.local/state` (even on Windows, with `<home>` = `USERPROFILE`); `service-local.json` there when `OPENCODE_DESKTOP_SERVER_CHANNEL=local`. Fallback lookup also checks `$OPENCODE_CONFIG_DIR/service.json` and `<config>/opencode/service.json` (CLI service config with `hostname`, `port`, `password`). Hosts `0.0.0.0`, `localhost`, `127.0.0.1` normalize to `127.0.0.1` **[V-rune]**.
- **Client wiring:** `opencode --server <url>` points the CLI at an existing server; `OPENCODE_PASSWORD` supplies its password **[V-docs]**.

## V2 HTTP API (`[V-spec]` unless noted)

**Conventions.** Every location-scoped operation accepts the query parameter `location[directory]=<abs path>` (URL-encoded `location%5Bdirectory%5D=...`); omitting it uses the server's default location. `POST /api/session` takes `location: {directory}` in the JSON body instead **[V-spec]**, **[V-rune]**. Response wrappers are `{location, data}` or `{data, cursor: {previous, next}}`; session creation and prompt return `{data: ...}`. Errors are JSON objects shaped `{_tag, message, ...}` (`UnauthorizedError`, `InvalidRequestError`, `SessionNotFoundError`, `ConflictError`, `LocationNotFoundError`, etc.) **[V-spec]**, **[V-local]**.

**Spec and docs endpoints.** Public spec: `https://opencode.ai/docs/openapi.json` (215 operations; no `servers` or `securitySchemes` entries, so base URL and auth come from runtime docs/probing). Locally on v2.4.1, `GET /openapi.json` returned 200 (spec JSON) and `GET /doc` returned HTML; `/api/openapi.json` and `/api/doc` returned 404 **[V-local]**. Use `GET /openapi.json` on the target server to confirm the installed contract **[Inferred]**.

| Method and path | Purpose / key fields |
|---|---|
| `GET /api/info` | Server identity: `{version, pid, hostname, urls[], paths, capabilities}`. No location. Health probe. Local v2.4.1 returned version, pid, hostname, urls, `paths.tmp`, `capabilities.persistentPty: true`. |
| `GET /api/location` | Resolve/register a location (`location[directory]`); returns public info including `directory` and `project`. `POST /api/location/reload` reloads it. |
| `GET /api/model` | `types` (default `chat`) plus location. Returns `{location, data: Model.Info[]}`; each has `id`, `modelID`, `providerID`, `name`, `capabilities`, `variants`, `cost[]`, `limit`, `status`, `enabled`, etc. `GET /api/model/default` returns the default. |
| `GET /api/provider`, `GET /api/provider/{providerID}` | Provider snapshots: `id`, `name`, `activation`, `package`, `settings`, etc. |
| `GET /api/agent`, `GET /api/agent/{agentID}` | Agents: `id`, `name`, `model`, `mode` (`primary`/`subagent`/`all`), `hidden`, `permissions`, `steps`, `description`, `system`. |
| `GET /api/config` | **Sensitive:** array of merged config documents plus discovery sources, lowest to highest priority. Local output contained user credentials/MCP secrets; never log or forward it raw. |
| `POST /api/session` | Body: optional `id` (idempotent create), `parentID`, `title`, `agent`, `model: {id, providerID, variant?}`, `location: {directory}`, `metadata`, `permissions: Permission.Ruleset`. Returns `{data: Session.Info}` (200). |
| `GET /api/session` | Cursor-paginated list; query `limit`, `order`, `search`, `parentID`, `archived`, `directory`, `project`, `subpath`, `cursor`. `GET/PATCH/DELETE /api/session/{sessionID}` read/update/delete; `POST /api/session/{sessionID}/fork`, `/move`, `/model`, `/agent`, `/compact`, `/revert/stage`, `/revert/commit`, `DELETE /api/session/{sessionID}/revert` also exist. |
| `POST /api/session/{sessionID}/prompt` | Send a user message. Body: `text` (required), optional `id`, `files[]`, `agents[]`, `skills[]`, `metadata`, `delivery`, `resume`. Returns `{data: Session.Inbox.User}` once queued, not when the agent finishes. |
| `POST /api/experimental/session/{sessionID}/wait` | Blocks until the session's agent stops running in this server process (204 when idle); experimental, may change. |
| `GET /api/session/{sessionID}/message` | Cursor-paginated messages: `limit`, `order=asc|desc`, `cursor`, `type` filter (`user`, `assistant`, `synthetic`, `system`, `shell`, `compaction`, `idle`, etc.). Items still in the inbox are excluded. |
| `POST /api/session/{sessionID}/interrupt?resume=true|false` | Stops the running agent; returns `{interrupted: boolean}`. `resume=true` continues pending steer input and next-in-line control items. |
| `POST /api/session/{sessionID}/command` | Run a named command in the session. Note from Rune source: the command POST runs until completion, unlike prompt admission. |
| `POST /api/session/{sessionID}/shell` | Run one shell command in the session working directory; emits `session.shell.started` then `session.shell.ended` with merged output. 204. |
| `GET /api/permission/request` | Pending permission requests (location-scoped). Saved rules: `GET /api/permission/saved`, `PATCH/DELETE /api/permission/saved/{id}`. |
| `POST /api/session/{sessionID}/permission/{requestID}/reply` | Body `{decision: "once"|"always"|"reject", message?}`; returns 204. |
| `GET /api/event` | SSE subscription (see below). |
| `GET /api/mcp`, `GET /api/skill`, `GET /api/plugin`, `GET /api/command` | Discovery of configured MCP servers, skills, plugins, commands. MCP has add/remove/connect/disconnect/resources and client-token operations under `/api/mcp/...`. |
| `POST /api/rpc/{rpcID}/{method}` | Generic plugin RPC call: body `{input: ...}` → `{output: ...}` (omitted fields mean no value) **[V-docs]**. |

**Prompt and subagents.** `delivery` is `steer` (default; delivered before the agent's next model call) or `queue` (waits until current work finishes); `resume: false` adds to the inbox without starting the agent. Sending the same message `id` again is idempotent and returns the original item; reusing an id in another session or for another item kind fails with 409 **[V-spec]**. `agents` items are `{name, mention?}` **[V-spec]**.

`parentID` on session creation creates a linked child session at the parent's location (the body `location` is ignored). Each time the child finishes running, its last reply is sent to the parent as a `<background-result kind="subagent">` message and the parent is woken, unless the parent has a staged revert. Child sessions inherit the parent's `metadata` and `permissions` unless overridden **[V-spec]**. This is the programmatic subagent mechanism; it is driven by session creation, not a separate "delegate" endpoint **[Inferred]**. Agents are configured in Markdown at `~/.config/opencode/agents/<name>.md` or `.opencode/agents/<name>.md` (frontmatter `description`, `mode: subagent`, `model`, `permissions`, `steps`, etc.) or inline under `agents.<id>` in config **[V-docs]**.

**SSE event stream (`GET /api/event`).** Send Basic auth and `Accept: text/event-stream`. Optional query `types=...` restricts event types server-side, but `server.connected` is always delivered. OpenAPI description: "Volatile by contract: a slow consumer overflows and fails the stream, and events during disconnection are missed." There is no replay/auto-reconnect; clients resubscribe and resync from HTTP reads **[V-spec]**, **[V-docs]**. The client library (`@opencode/client`) mirrors this and says a failed source ends current subscriptions **[V-docs]**.

Wire format observed locally on v2.4.1 **[V-local]**:

```text
data: {"id":"evt_...","type":"server.connected","data":{}}

: heartbeat
```

The stream used `data: <JSON>` blocks terminated by a blank line, plus SSE comment heartbeats (`: heartbeat`); no `event:` line was observed even though the OpenAPI schema lists an optional `event` field. A robust parser should ignore comment lines, read `data:` payloads, dispatch on the JSON `type`, and tolerate the schema's optional fields **[Inferred]** from **[V-local]**/**[V-spec]**. Rune treats `server.heartbeat` frames and empty event types as ignorable, and its reconnect logic assumes 15 s heartbeats with a 45 s idle timeout (official `defaultIdleTimeout = 45_000`) **[V-rune]**.

Every event in the OpenAPI union has `id`, `created`, `type`, `data`, optional `metadata`, optional `location`, and optionally `durable: {aggregateID, seq, version}`. The public spec's `V2Event` union lists 106 types, including: `server.connected`; `session.created`, `session.execution.started`, `session.execution.succeeded`, `session.execution.failed` (`{sessionID, error}`), `session.execution.interrupted` (`{sessionID, reason}`), `session.idle`, `session.status`; message streaming `session.text.started|delta|ended`, `session.reasoning.started|delta|ended`, `session.step.started|streamed|first-token|ended|failed`; tool lifecycle `session.tool.input.started|delta|ended`, `session.tool.called|progress|success|failed|durable`; inbox `session.inbox.enqueued|delivered|cancelled|delivery.changed`; `permission.asked`, `permission.replied`; catalog/config updates `model.updated`, `provider.updated`, `agent.updated`, `config.updated`, `plugin.updated`, `skill.updated`, `command.updated`, `mcp.status.changed`, `project.updated`, `worktree.updated`, `vcs.branch.updated`, `filesystem.changed`, `credential.*`, `pty.*`, `shell.*`, `form.*`, `experimental.*`, `tui.*`, `rpc.<rpcID>.<event>` **[V-spec]**.

Useful payloads **[V-spec]**:

- `session.text.delta`: `{sessionID, assistantMessageID, ordinal, delta}`; `session.text.started`: same without `delta`; `session.text.ended`: adds `text` and `native` metadata. Reasoning deltas use `session.reasoning.delta` with the same shape.
- `session.execution.*`: `{sessionID}` (failure adds `error: {type, message, status?, response?, retryAfterMs?}`; interruption adds `reason`).
- `session.tool.called`: `{sessionID, assistantMessageID, id, input, executed, native}`; `session.tool.success`: `{..., content, metadata, executed, native}`; `session.tool.failed`: adds `error`.
- `session.step.ended`: `{sessionID, assistantMessageID, finish, rawFinish, cost, tokens, snapshot, files, native}`; `session.step.started` includes `agent`, `model`, `started`.
- `permission.asked`: `{id, sessionID, action, resources[], save[], metadata, source, message}`; `permission.replied`: `{sessionID, requestID, reply}`.
- `server.connected`: `{stream: string|null}`. Locally it was the first event on a filtered subscription **[V-local]**.

**Rust client notes (reqwest + SSE) [Inferred].** Use `reqwest::Client` with per-request `.basic_auth("opencode", Some(password))` or a prebuilt `Authorization` header (Rune builds `Basic base64("opencode:<password>")` and only ever puts it in the Authorization header). For SSE, send `Accept: text/event-stream`, check status 200 and that `Content-Type` starts with `text/event-stream`, then consume `bytes_stream()` with an incremental UTF-8/line buffer and emit on blank-line boundaries; handle multiple `data:` lines, ignore `:` comments, and keep a bounded frame buffer (Rune errors on oversized frames and reconnects). On disconnect, reconnect with backoff and resync state by reading the session/messages, because events are volatile and not replayed. Rune's own client skips proxies on loopback, uses `ureq` blocking HTTP plus a hand-written HTTP/1.1 chunked+SSE decoder on worker threads (not a runtime dependency suitable for direct reuse), and wakes its UI through `rune::Waker` **[V-rune]** — for Companion, code against reqwest/tokio directly.

## Permissions (`[V-docs]`, `[V-spec]`)

Permissions are an ordered ruleset of `{action, resource, effect}` where `effect` is `allow|deny|ask`, `action`/`resource` support `*` and `?` wildcards, the last matching rule wins, and an unmatched operation defaults to `ask`. V2 uses `permissions` (not V1 `permission`), `shell` (not `bash`) and `subagent` (not `task`). Actions include `read`, `edit`, `glob`, `grep`, `shell`, `subagent` (resource = target agent ID), `skill`, `question`, `webfetch`, `websearch`, `generate_image`, `external_directory`, `execute`, `opencode_list_mcp_resources`, `opencode_read_mcp_resource`, and `<server>_<tool>` for MCP tools (hyphens kept, other characters sanitized to `_`). Rules merge low-to-high priority then global then agent-specific; session `permissions` are applied on top of agent rules and inherited by child sessions unless overridden **[V-spec]**.

Interactive flow: subscribe to `permission.asked`, inspect the pending request (`id` with prefix `per`, `sessionID`, `action`, `resources`, `save`, `source`, `message`), and answer with `POST /api/session/{sessionID}/permission/{requestID}/reply` and body `{"decision":"once"|"always"|"reject","message":...}` (204). `always` can save rules; pending requests are also listable via `GET /api/permission/request`. The CLI's `--auto` help text is "Auto-approve permissions that are not explicitly denied" **[V-local]**.

## Configuration, providers and local/free models

**Format and locations [V-docs].** JSON or JSONC; add `"$schema": "https://opencode.ai/config.json"`. Precedence from lowest to highest:

1. Global user config: `~/.config/opencode/opencode.json(c)` (on the local Windows install, `<home>\.config\opencode` per `opencode debug paths` **[V-local]**).
2. Project direct `opencode.json(c)` files discovered from the working directory up to the filesystem root, farthest merged first then closest.
3. Project `.opencode/opencode.json(c)` files in the same order; every discovered `.opencode` config overrides every direct config.
4. System directory: `%ProgramData%\opencode` (Windows), `/etc/opencode` (Linux), `/Library/Application Support/opencode` (macOS); it also loads `agents/`, `commands/`, `skills/`, `plugins/` machine-wide.
5. Managed settings with highest precedence: macOS managed preferences `ai.opencode.managed`; on Windows the `HKLM\SOFTWARE\Policies\opencode` `Config` string value. Policies under `policies` can restrict providers, MCP servers, skills and plugins.

**Custom OpenAI-compatible provider (V2 config key is `providers`) [V-docs]:**

```jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "providers": {
    "acme": {
      "name": "Acme",
      "env": ["ACME_API_KEY"],
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": { "baseURL": "https://llm.acme.example/v1" },
      "models": { "qwen3-coder": { "name": "Qwen 3 Coder" } }
    }
  }
}
```

Provider fields: `name`, `env`, `package`, `canonical`, `compatibility`, `settings`, `headers`, `body`, `models`; model entries can set `modelID`, `name`, `family`, `capabilities`, `variants`, `cost`, `limit`, `disabled`, etc. Runtime package choices include `@opencode/ai/providers/openai-compatible`, `openai-compatible/responses`, `openai`, `openai/chat`, `openai/responses`, `anthropic-compatible` and others.

**Local runtimes [V-docs].** Ollama is probed at `http://127.0.0.1:11434` and completion-capable models are auto-discovered; remote/proxied Ollama sets `providers.ollama.settings.baseURL` (include `/v1`; OpenCode derives native `/api/tags` and `/api/show` from it; optional `apiKey` is sent as a bearer token). LM Studio defaults to `http://127.0.0.1:1234/v1` and discovers language models from `/api/v1/models`. vLLM defaults to `http://127.0.0.1:8000/v1`, checks `/health` then `/v1/models`, and leaves discovered models with tools disabled because discovery cannot infer tool support. For any other OpenAI-compatible runtime, docs prescribe the custom-provider recipe with an explicit `models` list. `llama.cpp` is not named in the docs; configuring its OpenAI-compatible server via that custom recipe is **[Inferred]** and **[Unverified]** for tool-calling behavior. Default HTTP timeouts are 5 minutes to response headers (10 for Gemini/DeepSeek), 15 minutes between streamed chunks, with up to 3 retries; overridable via `settings.headerTimeout`, `settings.chunkTimeout`, `settings.timeout`.

**Free models [V-docs], [V-local].** Docs define free models as "an `opencode` or `opencode-go` model with no input price". Hide them with `OPENCODE_DISABLE_FREE_MODELS=1` (or `true`) on the server process, or `opencode service set env OPENCODE_DISABLE_FREE_MODELS 1` for the background service. Signed out, the `opencode` provider is absent until an OpenCode Console account is connected or `OPENCODE_API_KEY` is set. `opencode models` lists available models locally (v2.4.1 output included `opencode/*-free` IDs such as `opencode/deepseek-v4.1-flash-free` and several other `-free` entries, plus `opencode-go/*` entries) **[V-local]**. For a client, `GET /api/model` is the machine-readable catalog: locally it returned `{location, data: Model.Info[]}` with `cost` arrays such as `[{"input":0,"output":0,"cache":{"read":0,"write":0}}]`; selecting zero-input-cost `opencode`/`opencode-go` entries is the natural free-model filter **[Inferred]**. Model references use `providerID/modelID` with optional `#variant`; `Model.Ref` in requests is `{id, providerID, variant?}`. Unknown variants are resolution errors.

## MCP, plugins and ACP

- **MCP [V-docs], [V-spec]:** V2 config nests servers under `mcp.servers.<name>`. Local: `{type:"local", command:[...], cwd?, environment?, disabled?, codemode?, timeout?, protocol?, pool?}`; remote: `{type:"remote", url, headers?, oauth?, ...}` over Streamable HTTP. Use `{env:NAME}` substitution (not `$NAME`). `disabled: true` keeps a server configured but unconnected. CLI: `opencode mcp add <name> --url <url>`, `opencode mcp add <name> -- npx -y ...`, `opencode mcp list`. High-precedence config replaces the whole server object of the same name. Tools are exposed through Code Mode by default (`codemode: true`); set `false` to expose tools directly. Server status/resources events: `mcp.status.changed`, `mcp.resources.changed`.
- **Plugins [V-docs], [V-reg]:** config `plugins` array accepts npm package names (`pkg`, `pkg@1.2.0`), local directories (relative to the config file; directories only), `file://` URLs, or `{package, options}`. Disable an entry with a `-` prefix (`"-opencode.provider.*"`), wildcard `*` for all; arrays from applicable configs merge low→high. OpenCode auto-discovers direct `.ts`/`.js` files and immediate package dirs under discovered `.opencode/plugins/` and `~/.config/opencode/plugins/`. CLI: `opencode plugin add|list|check|update|remove`. Built-in `opencode.config.policy` and `opencode.provider.opencode` cannot be removed. V2 authoring package is `@opencode/plugin@2.5.1` (MIT); plugin RPC is callable over `POST /api/rpc/{rpcID}/{method}` and emits `rpc.<rpcID>.<event>` on `/api/event`. V1 plugin APIs are incompatible **[V-docs]**.
- **ACP [V-docs], [V-local]:** `opencode acp` runs OpenCode as an Agent Client Protocol agent (docs example: Zed `agent_servers.OpenCode = {command:"opencode", args:["acp"]}`), authenticating via existing provider credentials (`opencode auth login`, `acp --login`). It is an alternative stdio integration surface to the HTTP server; its protocol details were not evaluated here.

## SDKs, packages and languages

- **TypeScript/JavaScript [V-reg], [V-docs]:** `@opencode/client@2.5.1` (MIT) is the HTTP API client; docs show `import { OpenCode } from "@opencode/client"`, `OpenCode.make({baseUrl, headers})`, `client.session.create({location:{directory}})`, `client.session.prompt({sessionID, text})`, and `for await (const event of client.event.subscribe({types}))`. Subscriptions are live-only with no replay/auto-reconnect; filtered subscriptions still receive `server.connected`; a breaking iterator closes only that subscriber. Node-only `@opencode/client/service` adds `Service.discover/ensure/stop/headers`. `@opencode/sdk@2.5.1` (MIT) is an in-process host that executes the assembled server HTTP router in memory with no listener/network hop, with Promise and Effect APIs and `workerd` exports. `@opencode/ai@2.5.1` (MIT) is the schema-first model-calling library (its registry description mentions text, images, video, speech, transcription, decisions, embeddings). `@opencode/plugin@2.5.1` (MIT) is plugin authoring; `@opencode/schema` and `@opencode/cli` (bin `opencode`, `opencode2`) are also 2.5.1. `@opencode-ai/sdk@1.19.6` and `@opencode-ai/plugin@1.19.6` are legacy V1.
- **Rust [V-reg], [V-docs]:** the official `opencode-ai` crate (v0.1.1, MIT, `rust-version` 1.88, published 2026-12-12, repository `anomalyco/opencode`) is a "Schema-first multi-provider AI SDK for Rust (Rust port of @opencode/ai)" — a model-calling library (`Client::default_http()`, `OpenAi::from_env()`, `client.text(...)`, `client.stream(...)` yielding `StreamEvent::TextDelta`), **not** an OpenCode-server HTTP client. No official Rust server SDK is documented **[V-docs]**; whether an official one exists elsewhere is **[Unverified]**. A third-party crate `unofficial-opencode-sdk` 0.1.1 (MIT, published 2026-10-10, repo `f4ah6o/unofficial-opencode-sdk-rs`) advertises an unofficial Rust client for the OpenCode server HTTP and SSE APIs; it is not from anomalyco and its V2 compatibility is **[Unverified]**.
- **Python or other languages:** no official OpenCode server SDK in another language was found in the docs/registry checks; **[Unverified]** whether unofficial ones are maintained.

## OpenCode (Rune): how the official Rust desktop talks to the server

`anomalyco/opencode-rune` is MIT-licensed (root `Cargo.toml`), default branch `dev`, latest commit at inspection `d81fc4ced9c1d5924317f2791434ddc5f1c03a20` (2026-12-15). Its README describes OpenCode Desktop rewritten in Rust on the `rune` GPU UI framework (Metal/DX12/Vulkan/WebGPU), with native desktop builds published under `https://anoma.ly/release/opencode/desktop-rune/dev/` **[V-rune]**. It is not a Tauri app; the workspace has many crates, including `opencode-kit` ("OpenCode HTTP/SSE/WS client and session model for Rune apps", version 0.0.1, `license.workspace = true`), `opencode-runtime` (headless state machines), `opencode-servers` (multi-server registry, sidecar background-service state machine, health), `opencode-storage`, `opencode-search`, `opencode-ui`, etc. **[V-rune]**.

Verified implementation details in `crates/opencode-kit` and `crates/opencode-servers` (2026-12-15 checkout) **[V-rune]**:

- `client.rs`: reads the password from `OPENCODE_SERVER_PASSWORD`, local `service.json`, or a paired connect link; builds `Basic base64("<user>:<password>")` with username defaulting to `opencode`; only ever puts it in the `Authorization` header. GETs run on a worker thread, writes on another, `/api/event` on a third, waking the window through `rune::Waker`.
- `client/sse/dial.rs`: dials `GET {base}/api/event` directly (custom HTTP/1.1, chunked decoder, proxy/TLS support, no automatic redirects on writes) with `Accept: text/event-stream`, `Cache-Control: no-cache`, `Accept-Encoding: identity`, `Connection: close`, and requires HTTP 200 + `text/event-stream` content type.
- `client/sse/mod.rs`: borrowed zero-DOM deserialization for hot frames `session.text.delta`, `session.reasoning.delta`, `session.step.streamed`, `session.tool.progress`, `server.heartbeat`; invalid JSON becomes a stream error that triggers reconnect/resync.
- `client/streams.rs`: heartbeat liveness assumes a 15 s server heartbeat plus jitter margin; comments in `servers/link.rs` cite official `defaultIdleTimeout = 45_000` ms.
- `client.rs`: appends `location%5Bdirectory%5D=...` query values; resolves a directory with `GET /api/location?location%5Bdirectory%5D=.`; sends `X-OpenCode-Capabilities` on opted-in message/inbox reads to receive `media:<hash>` refs (fetched via `GET /api/experimental/media/{hash}`); prompt admission POST expects JSON with `data.id` matching the requested message id and keeps the outbox row on anything else; comment notes `POST /api/session/:id/command` runs until completion while prompt admission is timeout-capped.
- `local_service.rs`: parses `service.json` (`url` or `hostname`+`port`, optional `password`) exactly from the XDG state/config paths listed above, normalizing loopback hosts; `pairing.rs` redeems `<server>/auth/connect/<code>` expecting JSON `{"token": ...}` and stores it as the password.
- `opencode-servers/src/health.rs`: probes `/api/info` per listed server (every 10 s while any server has an endpoint); `probe.rs` treats 401/403 and SSO/login-wall redirects as auth failure.
- `Cargo.toml` dependencies include `ureq`, `tungstenite` (with rustls), `polling`, `socket2`, `zstd`. The crate description mentions WS (WebSocket) support; `tungstenite` is present, but the specific WebSocket endpoints used were not traced here **[Unverified]**.

**Implication for Companion [Inferred].** Rune's client is the best available official reference for the exact wire behaviour expected by OpenCode (auth, service discovery, idempotent prompt admission, SSE resync, permission handling). Its crates are internal workspace members (whether `opencode-kit` is published to crates.io is **[Unverified]**) and depend on Rune's `rune-core`/`Waker` runtime, so reusing the code directly is likely impractical; porting its protocol rules onto reqwest/tokio is the lower-risk path.

## Integration notes and open issues

- **Recommended connection sequence [Inferred]:** (1) discover endpoint + password — explicit user server, then `OPENCODE_PASSWORD`/`service.json` registration, else start a managed `opencode serve --hostname 127.0.0.1 --port <free> --service` or foreground process with `OPENCODE_PASSWORD`; (2) probe `GET /api/info` with Basic auth, distinguish 401/403 from unreachable and capture `version`; (3) fetch `GET /api/model?location[directory]=...` and `GET /api/agent` to populate the UI; (4) create a session with `location` and selected `model`; (5) subscribe `GET /api/event` before prompting; (6) `POST /api/session/{id}/prompt` with a client-generated message id for safe retries, and wait for `session.execution.succeeded|failed|interrupted` or `POST /api/experimental/session/{id}/wait`; (7) answer `permission.asked` via the reply endpoint; (8) render streaming text from `session.text.delta`/message reads with `ordinal` and the `assistantMessageID`; (9) on SSE drop, reconnect and reload messages/session to resync.
- **Observed discrepancy / risk list:** local v2.4.1 vs public 2.5.x packages; SSE has no `event:` line locally while the schema mentions an optional `event` field; `/api/experimental/session/{sessionID}/wait` is explicitly experimental; OpenAPI has no `servers`/`securitySchemes`; `GET /api/config` leaks secrets by design (treat output as sensitive); V1 docs/snippets still appear in search results (e.g., `@opencode-ai/sdk` `createOpencode`, `/session`, `Bearer` tokens) and must not be mixed with V2 routes; `llama.cpp` support is only via the generic OpenAI-compatible provider recipe; `--stdio` semantics and `opencode-kit` publish status are unverified.
- **Alternative surfaces [V-docs], [V-local]:** `opencode acp` (Agent Client Protocol stdio agent) and `opencode run --format json` exist if a server process is undesirable, but the HTTP+SSE V2 API is the surface documented for programmatic, multi-turn, streamed control.

## Sources

- OpenCode docs: https://opencode.ai/docs (canonical V2; `.md` variants used: `https://opencode.ai/docs/<path>.md`)
- OpenAPI specification: https://opencode.ai/docs/openapi.json
- Build docs: https://opencode.ai/docs/build/client.md , https://opencode.ai/docs/build/sdk.md , https://opencode.ai/docs/build/ai/rust.md , https://opencode.ai/docs/build/plugins.md
- Server, web, auth, pairing: https://opencode.ai/docs/cli/web.md ; CLI: https://opencode.ai/docs/cli.md ; ACP: https://opencode.ai/docs/cli/acp.md
- Config: https://opencode.ai/docs/config.md ; config schema: https://opencode.ai/config.json ; policies: https://opencode.ai/docs/policies.md
- Agents/subagents: https://opencode.ai/docs/agents.md ; permissions: https://opencode.ai/docs/permissions.md ; MCP: https://opencode.ai/docs/mcp-servers.md ; plugins: https://opencode.ai/docs/plugins.md
- Models: https://opencode.ai/docs/models.md ; providers and local runtimes: https://opencode.ai/docs/providers.md ; V1→V2 migration: https://opencode.ai/docs/migrate-v1.md
- npm registry (accessed 2026-12-15): https://registry.npmjs.org/@opencode%2fsdk , https://registry.npmjs.org/@opencode%2fclient , https://registry.npmjs.org/@opencode%2fai , https://registry.npmjs.org/@opencode%2fplugin , https://registry.npmjs.org/@opencode%2fcli , https://registry.npmjs.org/@opencode-ai%2fsdk
- crates.io (accessed 2026-12-15): https://crates.io/api/v1/crates/opencode-ai , https://crates.io/api/v1/crates/unofficial-opencode-sdk
- OpenCode (Rune): https://github.com/anomalyco/opencode-rune (branch `dev`, commit `d81fc4ced9c1d5924317f2791434ddc5f1c03a20`), especially `crates/opencode-kit/`, `crates/opencode-servers/`, `ARCHITECTURE.md`, `README.md`; raw file pattern `https://raw.githubusercontent.com/anomalyco/opencode-rune/dev/<path>`
- Main repo: https://github.com/anomalyco/opencode ; Rune framework: https://github.com/anomalyco/rune
- Local verification: `opencode v2.4.1` `--help`, `serve --help`, `models --help`, `service --help`, `--version`, `debug paths`, `models`, and a temporary authenticated `opencode serve` on 127.0.0.1 (HTTP probes and one filtered SSE subscription; stopped after testing)
