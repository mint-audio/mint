# Analysis lease library

This library coordinates Mint's PostgreSQL analysis queue. `Coordinator` accepts a caller-owned `PgPool` and the host's `ANALYSIS_REMOTE_ONLY == "true"` override. It reads controls on each claim and re-reads them after taking the admission advisory lock, recovers expired attempts, enforces global slots and execution windows, and returns a fresh UUID token and the selected database path. Register or refresh workers via `heartbeat`; the caller supplies engine and capability telemetry.

Admission creates the global settings row with serialized defaults if absent,
then holds a shared row lock through commit. Settings updates and upserts
therefore commit either before admission reads them or after that admission
commits. A committed pause prevents later admissions while it remains set;
already committed leases are not cancelled. The remote-only override is never
written into the stored defaults.

`start_backfill` snapshots eligible tracks and `advance_backfill` commits a
cursor and up to 500 queue changes atomically under the existing backfill
advisory lock. An exact 500-row final batch needs one more advance to mark it
queued. `missing` preserves existing v1/v2 jobs; `upgrade-v1` updates only
existing older jobs; `all` refreshes eligible non-running jobs, while preserving
already-pending v2 jobs. `enqueue` is separately bounded to 500 and supports
target, retry, refresh, upgrade and requester options. `cancel` invalidates
pending/running leases; global cancellation also stops a queuing backfill.
Like Node, cancellation does not clear worker activity telemetry. Snapshot
counts do not guarantee processing of tracks that later change eligibility.

The caller must validate/confine paths against its configured media roots and check leases while processing. `active` requires an unexpired running token and re-reads the current coalesced path. For Node compatibility `release` matches a running token even after expiration until recovery removes it; an old/foreign token cannot release a replacement. Like Node, release clears the specified worker's activity even if no token matches, so do not reuse worker IDs across unrelated work. A worker record has only one active-track field, not a per-slot registry. Calls expose database errors, and a process restart requires no in-memory state.

`periodic_maintenance` performs one bounded periodic enqueue, old-worker
pruning and stale-result refresh when analysis is enabled and unpaused. Each
operation changes at most 500 rows per pass; locked rows are retried on later
passes. Existing results remain readable while a refresh is pending. The
caller supplies the cadence and must advance backfills separately, including
while analysis is paused.

`ValidatedAnalysis::from_json_str` validates and canonicalizes v1/v2 measured data
against the pinned Node schema. `Coordinator::finish` accepts only this
validated type (or a nonempty failure error), fences on the live running
lease, and records the result and worker telemetry. It locks matching rows
before checking expiry against PostgreSQL's wall clock, rejecting a lease that
expires while waiting for a row lock; this is stricter than Node's
transaction-start `now()` check. It does not expose an
HTTP endpoint or enable a worker. Validation cannot prove that measurements
are genuine: callers must run the real analysis engine, never invent data.
As in Node, the track update commits before the separate worker telemetry
update; a telemetry error does not undo a saved result. Retries with the old
token cannot repeat the telemetry update.

Use `ValidatedAnalysis::from_json_str` for JSON text, and impose an input size
limit before parsing (the Node remote endpoint caps requests at 1 MiB).
The pinned Node Zod 4.6.7 measures string limits in Unicode code points.
This implementation intentionally rejects JSON containing lone UTF-16
surrogates rather than replacing them: such strings are accepted by Zod but
cannot be represented by `serde_json::Value`. It also rejects JSON nested more
than 128 objects/arrays deep, including unknown fields, to prevent stack
exhaustion when malformed JSON drops a partially constructed value; Node Zod
can accept such inputs. With repository Node
dependencies installed, verify the synthetic differential corpus from the
repository root using `node --import tsx --test services/analysis-rs/tests/node-schema-parity.mjs`.

`engine::analyze` hashes an already-open cache file, streams real FFmpeg PCM
through the DSP, and assembles a validated v2 result. `engine::analyze_v3` runs
the v2 and v3 analyzers on the same single decode pass and assembles a
`mint-dsp-v3` result (see below). Both check cancellation,
limits and cache-file stability; the caller must separately recheck the original
media before publishing. The decoder requires trusted FFmpeg/ffprobe binaries,
exclusive child-wait ownership and a quota-bounded private temporary filesystem.
Its protocol whitelist is not an OS sandbox; isolate its network and filesystem
access. `mintd`'s analysis role runs it through `pipeline-rs`
`analysis_worker`, which now produces v3.

## mint-dsp-v3

v3 is a strict superset of v2 (every v2 field keeps its meaning) so Smart Fades,
normalization and smart rules keep working. It adds, from one 16 kHz stream:

- `rhythm`: beat-tracked beats (Ellis DP over onset autocorrelation), downbeats
  and meter (3 or 4). The v2 `tempo.bpm` is overridden when rhythm confidence is
  at least 0.3, fixing v2 octave errors.
- `sections` (labels `A`–`L`, Foote checkerboard novelty over beat-synchronous
  chroma/timbre) and a `hook` (most repeated loud ~20 s window) for previews.
- `timeline`: u8 loudness and low/mid/high band curves (base64) for visualizers.
- `key`: replaced with high-resolution HPCP-style chroma (the v2 1024-point FFT
  biases keys towards B).
- `chromaprint`: AcoustID-compatible fingerprint (`rusty-chromaprint`, first
  120 s) for duplicate detection.
- `attributes`: Spotify-style energy/valence/danceability/acousticness/
  instrumentalness/speechiness/liveness, from DSP heuristics or the model tier.
- `embedding`, `tags`, `tiers`: learned tier output, `null`/empty without it.

The optional learned tier (`--features ml`, pure-Rust `tract-onnx`, no Python)
loads the Essentia Discogs-EffNet pack: a 1280-d embedding plus genre, mood,
theme, instrument and attribute heads. Weights are CC BY-NC-SA 4.0 and are never
vendored; operators install them into `MINT_MODELS_DIR` (an optional
`mint-model-pack.json` lists `files: [{path, sha256}]` which is verified on load).
A missing or invalid pack degrades to DSP-only analysis. Expected files:
`discogs-effnet-bsdynamic-1.onnx` plus the `*-discogs-effnet-1.onnx` heads and
their `.json` metadata from <https://essentia.upf.edu/models/>.

Budget on one low-end x86 core: ~0.6 s DSP CPU and ~12 MB RSS per 3–7 minute
track (decode dominates wall time); the model tier adds ~0.6 s CPU and ~65 MB
RSS. Measure with `cargo run --release --features ml --example v3_bench --
--models DIR FILES...` (requires `MINT_TEST_FFMPEG`/`MINT_TEST_FFPROBE`).

Versioning: `ANALYSIS_VERSION` is 3. Claims accept pending v2 or v3 rows, and
the embedded analysis worker produces v3.
`upgrade-v1` remains v1-only; use refresh/backfill `all` to move v2 to v3.

## Validation

`cargo test --locked` skips the PostgreSQL integration test unless one of these
mutually exclusive modes is configured:

- Local validation: set `ANALYSIS_TEST_PGPASSWORD_FILE` to a password file. This
  connects as `ubuntu` to `127.0.0.1:55439`, database `postgres`.
- Portable/CI: set `ANALYSIS_TEST_ADMIN_URL` to a PostgreSQL admin URL and
  `ANALYSIS_TEST_ALLOW_CREATE=1`. For safety the URL must explicitly specify a
  username, password, port, numeric loopback host (`127.0.0.1` or `[::1]`) and
  `/postgres`; query parameters, fragments and DNS names are rejected. Do not
  print the URL when it contains credentials.

The role needs database creation privileges. The test creates a uniquely named
database from `template0`, applies the Rust bootstrap schema, uses
synthetic data and drops only that database. Use an isolated test server, never
a production service. CI runs the URL mode against its fixture-only PostgreSQL.
Set `MINT_TEST_FFMPEG` and `MINT_TEST_FFPROBE` to trusted binaries for the real
synthetic-audio tests; `MINT_NODE_ORACLE` additionally enables Node parity checks.
