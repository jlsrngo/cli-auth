# cli-auth

Standalone Rust extraction of Arunika's Local-CLI auth stack:

- **`cred_store`** - credential store (`~/.arunika/local-cli-credentials.json`), harvest from
  installed CLI tools (Claude Code, Codex, Kiro, OpenCode, Antigravity), OAuth flows
  (Antigravity Google OAuth, Claude/Codex PKCE, OpenCode device flow, Kiro AWS SSO device flow),
  token refresh, sign-out markers, and quota parsers.
- **`bridge`** - OpenAI-compatible local bridge (`127.0.0.1:20188`) serving `/health`,
  `/v1/models`, and `/v1/chat/completions` (SSE or JSON) for `kiro/*`, `opencode/*`,
  `claude-*`, `gemini-*`/antigravity, and Codex models.
- **`provider`** - engine-style HTTP handlers for `/api/providers/local-cli/*` and
  `/api/oauth/:provider/*` (Google/GitHub profile OAuth), plus config helpers.
- **`server`** - loopback origin guard + optional HTTP Basic auth middleware and combined API router.

The source files are copied from Arunika (`core/arunika-llm-runtime`) and keep their original
`arunika_contracts::paths` / `arunika_contracts::perf` imports. `lib.rs` aliases this crate as
`arunika_contracts` (`extern crate self as arunika_contracts`) and ships the needed path/perf
modules locally (`paths.rs`, `perf.rs`), so the crate builds without the rest of Arunika.

## Build and test

```bash
cargo build
cargo test
```

Tests: 35 library unit tests, 1 binary arg test, 4 auth API integration tests, and 1 bridge
end-to-end test (41 total). The Python example can be tested against the standalone binary as
well.

## Run

```bash
cargo run --release
# or
target/release/cli-auth.exe
```

Defaults:

- Local-CLI bridge: `http://127.0.0.1:20188` (`/v1/models`, `/v1/chat/completions`, `/health`)
- Auth API: `http://127.0.0.1:4096` (`/api/providers/local-cli/*`, `/api/oauth/:provider/*`)

Options:

- `--port <PORT>` - API port (default: env `PORT` or `4096`)
- `--bridge-port <PORT>` - bridge port (default: env `CLI_AUTH_BRIDGE_PORT` or `20188`)
- `--no-bridge`, `--no-api`, `-h/--help`, `-V/--version`

Environment:

- `ARUNIKA_SERVER_USERNAME` / `Arunika_SERVER_USERNAME` - Basic auth username (default `arunika`)
- `ARUNIKA_SERVER_PASSWORD` / `Arunika_SERVER_PASSWORD` - Basic auth password; empty disables auth
  (API stays bound to loopback)
- Existing `PORT` / `CLI_AUTH_BRIDGE_PORT` for ports

The binary writes `~/.arunika/engine-info.json` (API url/port) and the bridge writes
`~/.arunika/bridge-info.json`, both read by `examples/chatbot.py`. Credentials live in
`~/.arunika/local-cli-credentials.json`; `connect` updates `~/.config/arunika/arunika.json`.

## API overview

Local-CLI auth endpoints (same paths as Arunika):

- `GET  /api/providers/local-cli/status` - connected sources, active CLI, quotas
- `POST /api/providers/local-cli/signin` `{source}` - harvest local CLI credentials
- `POST /api/providers/local-cli/oauth/start` `{target, openBrowser}` - start OAuth/device login
- `POST /api/providers/local-cli/oauth/status` `{requestId}` - poll (`pending` / `success` / `error`)
- `POST /api/providers/local-cli/connect` `{target, model}` - activate target + model
- `POST /api/providers/local-cli/login` `{target}` - open CLI login terminal / logout helpers
- `POST /api/providers/local-cli/refresh` `{source|target, action}` - refresh tokens or logout
- `POST /api/providers/local-cli/harvest`, `/models`, `/inject`, `/token`, `/discovered`, `/quotas`
- `DELETE /api/providers/local-cli/:source` - remove credentials and mark signed out

Profile OAuth: `GET /api/oauth/:provider/start|result|callback` (`google`, `github`).

Bridge: `GET /health`, `GET /v1/models`, `POST /v1/chat/completions`.

### Model routing

- `kiro/*` goes to Kiro; `opencode/*`, `big-pickle`, `*-free` go to OpenCode.
- `gemini-*`, `gpt-oss-*`, `*-agy`, `*-thinking`, and IDs present in Antigravity's live model
  list go to Antigravity.
- Bare `claude-*` IDs are disambiguated using Antigravity's known models and the configured
  active CLI: `claude-opus-5-5-high` after `--login antigravity` reaches Antigravity, while
  Claude Code IDs such as `claude-sonnet-4-6` stay on Claude.
- Explicit prefixes `antigravity/<model>` and `claude/<model>` override the routing above.
- When Antigravity is connected, `/v1/models` lists its live/persisted models (Gemini first
  when available), and `connect` without an explicit model picks a Gemini default.

### Auth behaviour

- Browser `Origin` headers from non-loopback origins are rejected with `403`.
- When a password is configured, requests need
  `Authorization: Basic base64(user:pass)` (or `?auth_token=base64(user:pass)`).
- When no password is configured, the API is open on loopback (origin guard still applies).

## Python example

`examples/chatbot.py` (stdlib only) works with either Arunika's engine/bridge or this standalone
binary, discovering `engine-info.json` / `bridge-info.json`:

```bash
python examples/chatbot.py --status
python examples/chatbot.py --login claude
python examples/chatbot.py --login opencode --no-browser
python examples/chatbot.py --model kiro/claude-haiku-4.5
```

## Standalone adaptations

- `src/provider/cli_diagnostics.rs`: `handle_local_cli_ping` no longer depends on Arunika's
  `LlmRuntime` axum extension; it probes loopback ports (`20188`, `20128`) directly.
- `src/bridge/mod.rs`: model routing no longer sends Antigravity's bare `claude-*` models to
  Claude Code, and `/v1/models` exposes live/persisted Antigravity models; `src/provider/local_cli.rs`
  prefers a Gemini model as the default Antigravity `connect` model.
- `src/server.rs` and `src/main.rs` are new: Basic-auth/origin middleware modelled on Arunika's
  `cors_and_auth_middleware` (without remote-access pairing) and the binary entrypoint.
- `src/provider/mod.rs` mounts only the auth-related routes (the catalog/cloud/config UI routes
  from Arunika's full provider router are not included).
- `src/paths.rs`, `src/perf.rs`, and `src/provider/config.rs` are unchanged copies from
  `arunika-contracts` / `arunika-llm-runtime`.

## License

GPL-3.0-or-later (see `LICENSE`). Sources originate from Arunika.
