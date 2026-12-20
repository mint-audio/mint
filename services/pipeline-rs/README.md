# Mint pipeline

The pipeline handles read-only library indexing, acquisition jobs and source verification, Spotify import, and expired playback queue cleanup. The Mint launcher starts the applicable roles through `mintd`. Normal installation does not run separate pipeline commands.

## Library indexing

The scanner compares metadata and source identity against the indexed media root and updates the database in bounded batches. It must not write originals, follow unsafe paths, or treat a failed scan as an empty library. Redis leases and PostgreSQL advisory locks serialize work; an expired lease is not an absolute distributed transaction fence. Stop between batches and await in-flight writes. Redis status is not a durable audit record.

## Acquisition and workers

Verify identity and supported media before publication. Keep the requested source evidence bound to the job and preserve member/DJ acquisition priority. Authorized volunteer workers use their own leased jobs; expired remote leases are recovered in bounded batches. Apply database changes before publishing notifications and reconcile from PostgreSQL after a Redis outage.

## Validation

Run `cargo test --locked` in this crate for unit tests. Integration cases use isolated PostgreSQL databases and, where required, dedicated Redis and media fixtures. Read the selected test for its required environment and credentials; never enable a fixture's database creation option on a live installation.
