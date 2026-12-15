# Writing an Extension (Plugin)

Extensions are versioned directories loaded at runtime; they cannot modify the
core and never receive permissions automatically.

## Layout

```text
my-plugin/
├── plugin.json
└── server.mjs        # or any executable speaking MCP over stdio
```

## Manifest (`plugin.json`, schema version 1)

```json
{
  "schema_version": 1,
  "id": "notes-helper",
  "name": "Notes Helper",
  "version": "1.0.0",
  "description": "Search and create local notes.",
  "author": "You",
  "homepage": "https://example.com/notes-helper",
  "license": "MIT",
  "permissions": {
    "filesystem": true,
    "network": false,
    "clipboard": false,
    "screen_capture": false,
    "microphone": false,
    "shell": false
  },
  "entry": {
    "type": "stdio_mcp",
    "command": "node",
    "args": ["server.mjs"],
    "env": ["NOTES_DIR"]
  },
  "tools": [
    {
      "name": "search_notes",
      "description": "Search notes by text (read-only).",
      "risk": "read_only",
      "input_schema": {
        "type": "object",
        "properties": { "query": { "type": "string" } },
        "required": ["query"]
      }
    }
  ]
}
```

Rules enforced by `companion-plugins`:
- `schema_version` must be `1`.
- `id` must match `^[a-z0-9][a-z0-9._-]{1,63}$` (no path separators or `..`).
- `entry.env` lists **environment variable names only**; values are inherited
  from the host environment when present. Secrets are never written in the
  manifest.
- Tool names are unique, `input_schema` is a JSON Schema object.
- Permissions default to `false`; declaring `network`/`shell` etc. is shown to
  the user at install time.

## MCP protocol

Companion spawns `entry.command entry.args` and speaks newline-delimited
JSON-RPC 2.0 (MCP stdio transport):

1. `initialize` → result, then notification `notifications/initialized`
2. `tools/list` → `{ tools: [{ name, description, inputSchema }] }`
3. `tools/call` `{ name, arguments }` → `{ content: [...], isError? }`

Requests have timeouts (`timeout` per call) and are cancelled on task
cancellation; the child process is killed on timeout/shutdown.

## Security model

- Every plugin tool call is mapped to `Action::CustomTool` and evaluated by the
  `PermissionEngine`. By default it requires specific user confirmation.
- Approving "once" authorizes only that exact call (digest-bound). Broader
  grants are scoped to session/task/global as chosen by the user.
- Plugins run as child processes with your user privileges. They are **not**
  sandboxed by the OS; only install extensions you trust and grant only the
  environment variables they need.

## Driving plugin tools

Tools are exposed to the planner as qualified names
`plugin__<plugin id>__<tool>` via `PluginRegistry::openai_tool_specs()`.
`PluginHost::call_tool` starts the MCP server lazily on first use.

## Testing your plugin

```bash
cargo test -p companion-plugins
```

The crate includes an end-to-end MCP stdio test using a small Node.js server
covering initialize, list, call, errors, timeouts and cancellation.