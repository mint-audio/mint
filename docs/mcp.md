# Mint MCP server

Mint ships a remote [Model Context Protocol](https://modelcontextprotocol.io) server inside `mintd` (crate `services/mcp-rs`). It lets an agent act as an extension of a Mint member: search, play, queue, playlists, devices, Jams, Blends, requests, issue-report triage and more.

- Endpoint: `POST <your Mint origin>/mcp` (stateless streamable HTTP, JSON responses; `GET`/`DELETE` return 405).
- Auth: `Authorization: Bearer mnt_…` personal access token. Create, list and revoke tokens in **Settings → Apps & API** (`GET/POST /api/mcp/tokens`, `DELETE /api/mcp/tokens/{id}`). A token is shown once and stored hashed; up to 20 active tokens per member.
- Signing in: clients that support MCP authorization need only the address. They open [Sign in with Mint](sign-in-with-mint.md) and the member agrees there. Such a client never sees the admin tools.
- Permissions: each tool call runs in-process against Mint's own API with a short-lived session for the token's member, so every permission check of the web app applies. Admin tools are hidden from non-admins. A **read-only** token only sees tools that do not change state.
- The server is mounted only when browser auth is enabled.

## Client configuration

```json
{
  "mcpServers": {
    "mint": {
      "type": "http",
      "url": "https://mint.example/mcp",
      "headers": { "Authorization": "Bearer mnt_…" }
    }
  }
}
```

Claude Code: `claude mcp add --transport http mint https://mint.example/mcp --header "Authorization: Bearer mnt_…"`.

Prefer a dedicated member account (or a read-only token) for unattended agents.

## Tools

Tools are declared in `services/mcp-rs/src/tools/`: library and discovery (`library.rs`), playlists and folders (`collections.rs`), queue and devices (`playback.rs`), Jams and Blends (`social.rs`), reports (`reports.rs`) and admin (`admin.rs`). Most are a declarative HTTP route plus a JSON schema; composites (queue edits, collection edits, report resolve) are small functions. Read-only tools are annotated so clients can auto-approve them; destructive ones are flagged.

### Issue reports (admin)

| Tool | Purpose |
| --- | --- |
| `reports_summary` | Open/resolved counts by category |
| `reports_list` | Search by status, category and text, paged |
| `report_get` | One report with its notes |
| `report_investigate` | Report plus library match, track info, lyrics and recent failed acquisitions |
| `report_add_note` | Record findings (up to 2000 characters) |
| `report_resolve`, `report_reopen` | Change status; an optional note is recorded first |
| `report_submit` | File a report (any member) |

Admins also get the `triage_reports` prompt and the `mint://reports/open` resource. Notes live in `issue_report_notes` (migration `0003`); tokens in `mcp_tokens` (migration `0004`).

## Development

```bash
cargo test --offline --manifest-path services/mcp-rs/Cargo.toml
```
