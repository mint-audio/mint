# Mint application database bootstrap

Mint's launcher provisions local storage and secrets. Before serving traffic,
`mintd-rs` calls this library to initialize the application database. The
bootstrap crate is a library, not a standalone launcher or secrets manager. See
[installation and operations](../../docs/self-hosting.md).

## Primary schema and forward migrations

`migrations/0000_init.sql` is the primary application schema for a new Mint
installation. The catalog database remains independently managed by catalog-rs.
Bootstrap initializes only an empty UTF-8 PostgreSQL database with the standard
`public` schema; it does not adopt an unjournalled schema or a previous Drizzle
installation, even if the old tables are empty. Use a separate empty database
for a fresh install and preserve the old database and secrets. There is no
in-place conversion, automatic reset, or data copy.

The baseline came from the older migrations at `61ecb85`, applied to an empty
PostgreSQL. It keeps the indexes, constraints and functions Rust uses, leaves out
what nothing reads any more, and also creates the schema that used to be made at
runtime.

To evolve the schema, add `migrations/0001_<name>.sql` (then `0002_…`, etc.)
and register its SQL, version, name and SHA-256 checksum in `src/migrations.rs`.
Do not edit applied migrations. Keep SQL transactional, qualify names for
objects in `public`, and check both a new database and an earlier Rust-baseline
installation. History in `mint_bootstrap.schema_migrations` must be a nonempty
exact prefix after initialization. Empty, unknown, missing, reordered, ahead,
and checksum-mismatched histories are refused; this is not a full drift check.

All pending SQL and journal writes commit together, with the initial admin when
using `initialize`. Mutating operations take a transaction-scoped PostgreSQL
advisory lock, with a 10-second lock timeout, 60-second statement and idle
transaction timeouts, and a 300-second overall deadline. The lock only coordinates
bootstrap-aware writers.

## Initialization and verification

`initialize(&PgPool, Option<InitialAdminConfig<'_>>)` applies pending migrations
and requires an active approved administrator. On an empty database or one
without an administrator, the caller must explicitly supply the new admin's
email, name, and password file. Existing active approved administrators are
never changed, and their startup does not read first-admin credentials. An
existing inactive/unapproved admin or matching account prevents automatic
creation. Migration and administrator changes are atomic.

The password file must be a regular file owned by the effective user with no
access for group or others. Symlinks and `..` path components are refused. At
most one trailing LF and the immediately preceding CR are removed; other
whitespace is preserved. Passwords are limited to 1024 UTF-8 bytes and must not
be empty or contain NULs. Mint stores a salted Argon2id hash, not the password.
Keep database configuration, password files, and logs private.

`verify(&PgPool)` checks the complete pinned history, the `public.users` and
`public.tracks` tables and an active approved admin in a bounded read-only
snapshot. It doesn't repair schema drift or prevent subsequent writes. Errors
omit database diagnostics and credentials. If a timeout or failed COMMIT leaves
the outcome unknown, inspect saved migration and admin state before retrying.

## Validation

`cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and
`cargo test --locked` run without a database. The ignored integration tests need
a disposable UTF-8 PostgreSQL cluster on a numeric loopback address. The URL must
name `mint_bootstrap_test` or `mint_bootstrap_test_<suffix>`, with an explicit port
and user and no password, query, or fragment. The role connects to `postgres`,
creates uniquely named fixture databases from `template0`, and drops only those
it created.

```sh
BOOTSTRAP_TEST_ALLOW_CREATE=1 \
BOOTSTRAP_TEST_URL=postgres://ci@127.0.0.1:5432/mint_bootstrap_test_ci \
BOOTSTRAP_TEST_PASSWORD_FILE=/absolute/path/to/pgpassword \
cargo test --locked --test postgres -- --ignored
```

Alternatively provide `BOOTSTRAP_TEST_PASSWORD` instead of the password file;
never supply both. No Node or `.env` loading is needed. The tests cover fresh
initialization, repeat and concurrent startup, read-only verification, refusal
of legacy and unjournalled schemas, and search/acquisition schema behavior.
