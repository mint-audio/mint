# Mint metadata catalog

The Mint launcher runs this catalog inside `mintd`, with its own PostgreSQL
database and a loopback listener. The Rust bootstrap initializes the catalog
before use and refuses legacy or unrecognized schemas without changing them.
Keep the listener and credentials private; the browser reaches catalog features
through the Mint API.

## Search and provider scope

Search and entity reads preserve source-scoped IDs and provenance. Do not infer
identity from matching text or blend records without verified source links.
Lexical search reports when a hybrid request is degraded; do not treat an
unavailable provider as an empty result or silently substitute another source.
Album tracklists retain release, disc and track occurrence order.

`MUSICBRAINZ_CONTACT` identifies the operator to the [MusicBrainz API](https://musicbrainz.org/doc/MusicBrainz_API).
Set it to a real contact URL or email before enabling requests.
`CATALOG_MUSICBRAINZ_ARTIST_WORKER` controls optional worker jobs, and
`CATALOG_RS_DEMAND_ENABLED` controls demand intake. Keep provider metadata,
bridge tokens and credentials in their intended trust boundaries. Provider
access and data reuse require the necessary permissions; do not use browser
cookies or credentials in logs, examples, or URLs.

Use the [launcher guide](../../docs/self-hosting.md) for installs. Standalone
catalog commands are intended for development and diagnostics only.

Music search is done by the first plugin that offers `music`. The standalone catalog
finds it in the file named by `MINT_LOCAL_PLUGINS` (see [`plugin-rs`](../plugin-rs/README.md));
`CATALOG_RS_YTMUSIC_SEARCH_ENABLED=true` turns the search on. Without such a plugin it
answers as when it is switched off.

## Search in the apps

Search in the browser and the phone app goes through `/api/music/catalog/search`.
The API reaches the catalog only at the origin in `MINT_CATALOG_URL` (no path,
credentials, query or fragment), over HTTP/2 (h2c for plain HTTP). A source that is
not set up, switched off or failing shows as unavailable, and failures are not
cached. Results are names of songs, not proof that a song can be played.

Both apps send `kind=song` and `kind=mixed` (artists and albums in one lookup, each
row with its `kind`) and show each part as it arrives. Typing on cancels the old
requests down to the catalog's queue. Suggestions come from recent searches and
names already found, never from a request of their own; `corrected` in either
answer becomes the "Did you mean" line. Artist and album pages keep the plugin's
order and never merge rows of different sources by guessing.

## Catalog database schema

`migrations/0000_init.sql` creates the catalog search, job, and mirror snapshot
schema and its initial budget and source-control rows. The catalog is separate
from the application database. Initialize it in an empty PostgreSQL database;
an existing catalog from the old version ladder or an unrecognized schema is
refused without alteration. Preserve the old database and use a separate empty
one for a fresh install. If you load a MusicBrainz mirror into the same database,
initialize the catalog first.

The bootstrap records migration versions, names, and SQL checksums in
`public.mint_catalog_schema_migrations`. Add future transactional SQL after the
baseline and register it in `src/bootstrap.rs`. Keep already applied files
unchanged. Startup serializes migration checks and writes in one transaction
and does not recreate or rewrite catalog data on restart.

## Validation

Run `cargo test --locked` in this crate. The ignored database tests use
`MINT_CATALOG_RS_TEST_DATABASE_URL` and require a disposable IPv4 loopback
database named `mint_catalog_rs_test` (or its fixture-suffixed form).
Some mirror tests require `CREATEDB` for their own fixture databases. Do not
run the tests against a shared or production server.
The catalog bootstrap integration tests additionally require
`MINT_CATALOG_BOOTSTRAP_TEST_ALLOW_CREATE=1` and the loopback cluster's port, user,
and password file in `MINT_CATALOG_BOOTSTRAP_TEST_{PORT,USER,PASSWORD_FILE}`.
