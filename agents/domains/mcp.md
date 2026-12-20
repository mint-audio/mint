# MCP server (`mcp`)

> Remote Rust Model Context Protocol server mounted in `mintd` exposing Mint member and admin actions, including issue-report triage, to agents.

## Boundaries

- Owns `services/mcp-rs` (`POST /mcp`, `/api/mcp/tokens*`, the `/api/v1` developer REST API and its OpenAPI/docs page) and the Apps & API settings panel. Tools dispatch in-process into the api-rs router as the token's member with a short-lived session; never bypass its permission checks or query domain tables here (only `mcp_tokens` and sessions).

## Invariants

- Admin tools stay hidden from non-admins; read-only tokens hide all mutating tools; tokens are stored hashed and shown once; resolve/reopen record a note first.

## Entry points and gotchas

- `docs/developer-api.md` and `src/v1.rs` (endpoint table; each endpoint reuses an MCP tool, so a new endpoint needs the tool's argument names as its path/query names and a test-covered table row), `docs/mcp.md`, then `services/mcp-rs/src/rpc.rs` and `src/tools/reports.rs`.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Remote Rust Model Context Protocol server and public /api/v1 developer REST API mounted in Mint, exposing member and admin actions, including issue-report triage, to agents and integrations.
- **Read before editing:** [docs/mcp.md](../../docs/mcp.md), [docs/developer-api.md](../../docs/developer-api.md).
- **Imports from:** none
- **Imported by:** [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map mcp` (exports, line counts, cross-domain import edges).

### Owned files (28)

- `apps/web/src/browser/` `agent-access.tsx`
- `docs/` `developer-api.md`, `mcp.md`
- `services/bootstrap-rs/migrations/` `0009_mcp_tokens.sql`
- `services/mcp-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`
- `services/mcp-rs/src/` `agent.rs`, `api.rs`, `auth.rs`, `help.rs`, `help_list.rs`, `lib.rs`, `oauth.rs`, `rpc.rs`, `schema.rs`, `tokens.rs`, `v1.rs`, `v1_audio.rs`, `v1_docs.rs`
- `services/mcp-rs/src/tools/` `admin.rs`, `collections.rs`, `library.rs`, `mod.rs`, `playback.rs`, `reports.rs`, `social.rs`, `studio.rs`

### Validate

No owned automated tests; add focused tests with behavior changes.

```bash
npm run typecheck -w @mint/web
cargo test --offline --manifest-path services/mcp-rs/Cargo.toml
```

> Schema changes require validation against disposable PostgreSQL databases. Do not rewrite applied migrations.

<!-- agents:generated:end -->
