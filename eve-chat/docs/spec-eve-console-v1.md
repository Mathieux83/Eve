# Spec — Eve Console v1

## Problem Statement

L'utilisateur ne voit pas le travail d'Eve et de ses sous-agents : ils tournent sur la VM d'Eve, sans interface visible sur son PC. Il veut « une app comme T3 Code, spécialement pour Eve et ses sous-agents, pour voir où ça en est ».

## Solution

Une page web unique, servie depuis son PC sur le tailnet (port 8766), auto-rafraîchie, qui montre : présence d'Eve, agent runs actifs (tâche, statut, durée, dernier progrès), commandes Eve Run récentes et leurs résultats, derniers messages du chat, tâches en cours/terminées.

## User Stories

1. As the user, I want to open one local URL and immediately see whether Eve is online, so that I know if she is working.
2. As the user, I want to see each active sub-agent with its task, status, elapsed time and last progress, so that I know who does what and why.
3. As the user, I want to see recent Eve Run commands with their exit code and output tail, so that I can verify what ran on my PC.
4. As the user, I want to see the latest chat messages, so that the console and the terminal chat tell the same story.
5. As the user, I want the page to refresh itself, so that I never have to reload to follow progress.
6. As the user, I want a clear "stale" indication when Eve's status stops updating, so that I don't trust old data.
7. As the user, I want the console reachable only on my tailnet with the chat token, so that nobody else can see my activity.

## Implementation Decisions

- New `console` crate in the existing workspace, binary `eve-console`, reusing tokio/serde/serde_json/chrono already present. HTTP/1.1 hand-rolled minimal (GET only, two routes) — no new web-framework dependency, justified by the tiny surface (one page + one JSON endpoint) and the "no heavy dependencies" constraint.
- Binds `EVE_CONSOLE_BIND`, default at the time the PC tailnet IP (`<ip-tailnet-pc>:8766`, tailnet only; current default is `127.0.0.1:8766`, tailnet bind is explicit). Same token as the chat: page opened with `#token=<token>` fragment (never sent to the server), `/api/status` requires `Authorization: Bearer <token>` header (constant-time compare), 403 otherwise; query-string tokens are refused.
- `GET /` serves an embedded single-page HTML (inline CSS/JS, no external assets) that polls `GET /api/status` every 3 s.
- `GET /api/status` aggregates three local sources: `status.json` (Eve snapshot), `commands.jsonl` + `results/` (last 10 Eve Run commands), `chat.jsonl` (last 15 messages). Snapshot older than 15 s is flagged stale.
- Status channel (ADR 0001): bridge daemon publishes a `status` envelope every ~5 s over its existing WebSocket; eve-chat-server persists it atomically to `status.json`. The snapshot wraps an Eve-maintained source file (agent runs + tasks) with bridge facts (generated_at, inbox last message time).
- Deployed like eve-chat-server: hidden scheduled task `EveConsole`, start script alongside `start-server-v2.ps1`.

## Testing Decisions

- Good tests assert external behaviour at public seams, not internals.
- Seams: (1) pure parsers/aggregator producing the `/api/status` JSON from fixture files; (2) HTTP request→response function (routes, token check, status codes) without sockets; (3) bridge snapshot builder from source-file content.
- Prior art: `common` crate unit tests (serde roundtrips) — same style, `cargo test` per crate.

## Out of Scope

- Sending commands or messages from the console (read-only v1).
- History browsing beyond the recent windows, search, charts.
- Authentication beyond the shared chat token; HTTPS (tailnet-only).
- Automatic discovery of sub-agents inside the bridge (v1 snapshot is Eve-reported).

## Further Notes

- The TUI chat latency issue is a sibling chantier, not part of this spec.
- Snapshot source schema (Eve-maintained file `status-source.json` on the VM, wrapped by the bridge): `agents[]` items carry `task`, `status` (`running` | `done` | `failed`), `started_at` (RFC3339) and `progress` (short text); `tasks[]` items carry `label` and `done` (bool). Eve updates this file on delegation events; the bridge adds `generated_at` and `inbox_last_ts`.
- Freshness is judged on the PC by the receipt time (status.json mtime), not by comparing VM and PC clocks.
- Start/deploy scripts are kept in the repo under `scripts/` and installed to `C:\Users\Public\eve-chat\`.
