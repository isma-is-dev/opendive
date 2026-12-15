# ADR-0002: OpenCode V2 HTTP/SSE API as the Code Mode integration

- Status: accepted (2026-12-15)
- Context: Code Mode must use OpenCode as the coding engine rather than
  reimplementing a coding agent. OpenCode v2.4+ replaced the V1 `/session`,
  `/event` routes with `/api/...` endpoints (`GET /api/info`,
  `POST /api/session/{id}/prompt`, `GET /api/event`, etc.) and HTTP Basic auth
  with fixed username `opencode`.
- Decision: `companion-opencode` implements the V2 surface with tolerant JSON
  decoding, SSE event parsing (`{id,type,data}`), service discovery from
  `service.json`, `OPENCODE_PASSWORD` env support and a one-shot
  `opencode run` CLI fallback. Health probe falls back to V1 routes for older
  servers. We never log `/api/config` (may contain credentials).
- Consequences: verified against a local mock and aligned with the public
  spec; users must run `opencode serve` (or use the background service) for
  streaming Code Mode; CLI fallback is marked experimental.