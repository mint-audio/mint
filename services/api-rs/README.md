# Mint HTTP API

The Mint launcher hosts the Axum API in `mintd`. The browser bundle and its
same-origin API are served behind Caddy. The API owns sessions, access and
membership, library and playlists, playback, device control, admin operations
and volunteer worker requests.

Browser sessions use cookies; volunteer worker endpoints use separate bearer
credentials and leased jobs. Playback checks membership and reads from the
private media service. Keep the upstream listeners private, and only accept
forwarded headers from the configured proxy. The optional Spotify own-audio
upload receiver accepts a bounded, signed upload grant, not arbitrary local
file paths.

See the [launcher guide](../../docs/self-hosting.md) for deployment settings.
Run `cargo test --locked` in this crate for route and library tests. The
database integration tests require disposable PostgreSQL; consult the selected
test for its environment and opt-in flags.
