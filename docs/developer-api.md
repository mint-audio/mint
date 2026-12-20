# Developer API

Mint exposes a versioned REST API at `/api/v1` so you can build integrations — dashboards, bots, Shortcuts, home-automation hooks, alternative clients. It acts as the member who created the token, through the same permission checks as the Mint apps.

- **Interactive reference:** `https://<your-mint>/api/v1/docs` (try requests from the browser).
- **OpenAPI 3 description:** `https://<your-mint>/api/v1/openapi.json` — feed it to a client generator.
- **Implementation:** `services/mcp-rs/src/v1.rs` (endpoint table) and `v1_docs.rs` (spec + docs page).

## Authentication

Create a personal access token under **Settings → Apps & API** (the same tokens power the [MCP server](mcp.md)) and send it on every request:

```bash
curl -H "Authorization: Bearer $MINT_TOKEN" https://mint.example.com/api/v1/me
```

To act for other members, let them sign in: [Sign in with Mint](sign-in-with-mint.md) gives your app a token for each of them.

| Token type | Allowed |
| --- | --- |
| Full access | Every endpoint of the member |
| Read-only | `GET` endpoints only; changes return `403 read_only_token` |

Tokens are shown once, stored hashed and revocable at any time. Administrator-only actions are not part of the v1 surface. Browsers may call the API from any origin (CORS is open because requests carry a bearer token, never cookies) — do not embed a token in public client code.

## Conventions

- JSON in, JSON out. Identifiers are UUIDs for library tracks, playlists, playlist entries and devices; catalog ids are opaque strings.
- Responses are the documents Mint's apps use, returned unchanged; field names are camelCase.
- `PUT`/`DELETE` toggles (likes, saved albums, follows, exclusions) are idempotent and take no body.
- A song the catalog marks as explicit has `explicit: true`; a missing or false value means clean or not known yet.
- Lists accept `page` (from 1) where documented; `tracks?ids=` accepts up to 100 comma-separated ids.
- Playlist edits fetch the current `revision` for you; pass `revision` in the body to opt into optimistic concurrency.
- Every response has `X-Request-Id`; quote it when reporting problems.

### Errors

```json
{"error": {"status": 404, "code": "not_found", "message": "…"}}
```

Codes: `invalid_request`, `invalid_json`, `unauthorized`, `forbidden`, `read_only_token`, `not_found`, `method_not_allowed`, `conflict`, `too_large`, `rate_limited`, `unavailable`, `error`.

### Rate limits

180 requests per minute per member (shared by all of that member's tokens). Each response reports `X-RateLimit-Limit`, `X-RateLimit-Remaining` and `X-RateLimit-Reset` (seconds); a `429` also sends `Retry-After`.

## Endpoints

| Area | Endpoints |
| --- | --- |
| Users | `GET /me`, `GET /me/preferences`, `PUT /me/preferences/private-session`, `GET /users/search` |
| Search | `GET /search?query=`, `GET /search/catalog?query=&kind=song\|album\|artist` |
| Browse | `GET /browse/home`, `GET /browse/discover` |
| Catalog | `GET /catalog/artists/{id}`, `/catalog/albums/{id}`, `/catalog/charts/{slug}` |
| Tracks | `GET /tracks?ids=`, `/tracks/{id}`, `/tracks/{id}/lyrics`, `GET /tracks/{id}/audio` ([audio files](#audio-files-for-dj-software)) |
| Library | likes, exclusions, saved albums, followed artists, history under `/me/…` |
| Requests | `GET`/`POST /me/requests` (ask Mint to find music by name) |
| Playlists | `GET`/`POST /me/playlists`; `GET`/`PATCH`/`DELETE /playlists/{id}`; tracks and collaborators sub-resources |
| Player | `GET`/`PUT`/`DELETE /me/player/queue`, `POST /me/player/queue/tracks`, `PUT /me/player/shuffle`, `GET /me/player/devices`, `POST /me/player/devices/{deviceId}/commands`, `GET /me/player/commands/{commandId}` |
| Social | `GET /me/jam`, `GET /me/blends` |

The docs page lists parameters and body fields for every endpoint.

### Examples

```bash
# Search the library
curl -H "Authorization: Bearer $T" "$MINT/api/v1/search?query=joji"

# Create a playlist and add songs
curl -H "Authorization: Bearer $T" -H 'Content-Type: application/json' \
  -d '{"title":"Road trip"}' "$MINT/api/v1/me/playlists"
curl -H "Authorization: Bearer $T" -H 'Content-Type: application/json' \
  -d '{"trackIds":["<track-uuid>"]}' "$MINT/api/v1/playlists/<playlist-uuid>/tracks"

# Like a song
curl -X PUT -H "Authorization: Bearer $T" "$MINT/api/v1/me/likes/<track-uuid>"

# Remote-control a device (action: play, pause, next, previous, seek, volume, …)
curl -H "Authorization: Bearer $T" -H 'Content-Type: application/json' \
  -d '{"action":"volume","value":40}' "$MINT/api/v1/me/player/devices/<device-uuid>/commands"
```

## Audio files for DJ software

`GET /tracks/{id}/audio` streams a song from the member's library, so DJ software, samplers and other tools can load the files they are allowed to play. Sign the member in with [Sign in with Mint](sign-in-with-mint.md) and the `library.read` scope (a personal token works too); the app only ever sees that member's music.

```bash
# The original file, saved as "Artist - Title.flac"
curl -OJ -H "Authorization: Bearer $T" "$MINT/api/v1/tracks/<track-uuid>/audio?download=1"

# Seek or resume: ordinary HTTP Range requests (206 Partial Content)
curl -H "Authorization: Bearer $T" -H "Range: bytes=1000000-" "$MINT/api/v1/tracks/<track-uuid>/audio"
```

| Query | Meaning |
| --- | --- |
| `format` | Leave out for the original file. Or `mp3`, `mp3-small`, `opus`, `opus-standard` for a converted copy |
| `download` | `true` sends the file as an attachment instead of inline |

`Content-Type` tells the real format, and `Content-Disposition` names the file after the song. `HEAD` works too. Find track ids with `GET /search`, `GET /playlists/{id}` or `GET /me/likes`. Downloads share the member's plan and rate limit, and a song must be one they may play, otherwise the answer is `404`.

## Versioning

`/api/v1` is stable: new endpoints and fields may be added, but existing ones are not removed or reshaped. Breaking changes would ship as `/api/v2` alongside it. The version is also sent as `X-Mint-Api-Version`.

## Adding an endpoint

Each endpoint is one row in `ENDPOINTS` (`v1.rs`) that reuses an [MCP tool](mcp.md) by name; path and query names must equal the tool's argument names, which `cargo test` verifies. The OpenAPI spec and docs page are generated from the table and the tool schemas, so nothing else needs editing.
