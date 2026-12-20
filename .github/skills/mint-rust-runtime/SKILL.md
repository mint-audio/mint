---
name: mint-rust-runtime
description: Change or debug Mint's Rust HTTP API, worker, service composition, or PostgreSQL schema.
---

# Mint Rust runtime

Trace the request through the router, authorization middleware, query or worker, and the browser caller. Keep account and admin authorization server-side. Do not return private storage paths or provider credentials to clients.

- Use `services/bootstrap-rs` for the application schema and `services/catalog-rs` for the separate catalog schema.
- Compare schema usage in handlers, worker leases, foreign keys, and startup checks before deleting a database object.
- Verify new installs against empty PostgreSQL. Do not point fixtures or migrations at a live install.
- Run focused `cargo test --locked --manifest-path services/<crate>/Cargo.toml` selectors and verify malformed or unauthorized requests alongside successful ones.
