# mintd

The Mint launcher starts `mintd` to host the browser, API, catalog and realtime
gateway and supervise background roles for the library and jobs. PostgreSQL,
Redis and the media service run separately. Keep the media service on loopback,
its library roots read-only, and provider credentials out of its environment.

Use the [launcher guide](../../docs/self-hosting.md) to start and configure
Mint. The launcher supplies private listener addresses, database credentials,
media roots and the browser build; Node.js is not needed at runtime.

On startup, the runtime initializes the application and catalog databases as
needed. Missing required configuration or failed initialization prevents the
affected runtime from coming up. Neither bootstrap upgrades a legacy database
in place.

Run `cargo test --locked` in this crate for supervisor tests. Select integration
tests explicitly and use disposable PostgreSQL and Redis. To exercise the
entire startup and restart path, use the [CI launcher smoke test](../../deploy/ci/launcher-smoke.sh)
with an isolated Mint home.
