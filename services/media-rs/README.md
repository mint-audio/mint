# Mint media service

Linux-only internal gRPC service (`mint.media.v1.Media`), listening on
`0.0.0.0:50051`. Set `MUSIC_DIR` to the indexed read-only music directory
(default `/music`); mount it read-only and restrict the port to trusted
internal services.
There is no authentication or TLS: the caller and private network must enforce
access. This is not a public API, and it does not persist a library.
The Mint launcher binds the service to loopback and supplies its music roots.
`MEDIA_GRPC_LISTEN` may override the bind address; use `127.0.0.1:0` for an
isolated test server, which prints its selected address on startup. Never
publish this unauthenticated service to a public network. The `healthcheck`
subcommand targets the configured nonzero port; it cannot discover an
ephemeral port selected by another process.

The gRPC health method is `mint.media.v1.Media/Health`; the `healthcheck`
subcommand calls it. There is no HTTP endpoint.

Build with a Rust toolchain: `cargo build --release`; validate with
`cargo fmt --check` and `cargo test`. Test fixtures are synthetic silent audio
generated with FFmpeg; the ADTS fixture has a synthetic ID3 tag. The service
opens only regular files with supported audio extensions (MP3, FLAC, Ogg/Opus,
M4A/MP4, AAC, WAV/WAVE and AIFF).
Extension recognition does not verify codecs. Symlinks and non-UTF-8 or unsafe
names are omitted; symlinks are never followed, including during reads. IDs are
case-sensitive relative paths, not durable track identities. A renamed file is
a new ID. No host paths are returned. Both roots must be trusted: hard links
inside a root are indistinguishable from other regular files.

Optionally set `MEDIA_ACQUIRED_DIR` to a second existing directory for acquired
or upgraded files, readable and searchable by the service account. The media
service does not write to either root. It has no default, and an inaccessible or final-symlink
directory fails startup. It is not created by the service. `MUSIC_DIR` retains
its existing meaning and `ScanLibrary` always scans only that indexed root.
The acquired root is not inferred from `MUSIC_DIR` or scanned separately.

The additive `MediaRoot` enum selects the source for `ReadFileRequest.root`
(field 5), `ReadMp3Request.root` (field 3), and `ReadArtworkRequest.root`
(field 2): `MEDIA_ROOT_INDEXED = 0` (also the omitted/legacy default) or
`MEDIA_ROOT_ACQUIRED = 1`. Unknown values return `INVALID_ARGUMENT`; acquired
when not configured returns `FAILED_PRECONDITION`, without falling back to
the indexed root. `id` is always a relative identifier within the selected
root, never an absolute host path; both roots use the same no-follow,
descriptor-relative opening and format/resource checks. The caller must map
an authorized track's selected stored path to the appropriate root and
relative ID; the unauthenticated service does not make that authorization or
path-provenance decision. Selecting a root expands what trusted callers can
read, so never expose this RPC directly to clients.

## Private analysis originals

The separate `mint.media.v1.AnalysisMedia` service runs on the same listener;
it does not change `Media` or require another process. `StreamOriginal` and
`InspectOriginal` accept `AnalysisOriginalRequest { id, root }` using the
same root selection, supported extensions and confined open as `ReadFile`.
Only regular, nonempty originals of at most 2 GiB are accepted. Both RPCs
require the same trusted private network as `Media`: they perform no user,
track, lease or result authorization. Never forward a caller-supplied path
without independently authorizing and mapping it to a root and relative ID.

`StreamOriginal` sends exactly one fingerprint header then up to 64 KiB data
messages. The fingerprint and bytes come from the same securely opened file
descriptor. `size_bytes` is exact; `mtime_seconds` (signed Unix seconds) and
`mtime_nanos` (0–999999999) preserve the filesystem timestamp, while `mtime_ms`
is a protobuf double calculated in Node `fs.stat().mtimeMs` compatible
milliseconds, including fractional milliseconds. JavaScript consumers should
preserve the double, not truncate it to an integer; use seconds/nanoseconds
when exact timestamp comparison is needed. `identity_token` is a private
versioned metadata comparison value from that descriptor's device, inode and
nanosecond ctime. Version 1 has a one-byte version followed by four 64-bit
big-endian values (device, inode, signed ctime seconds and signed ctime
nanoseconds). Compare the whole token, do not interpret or log it, and keep it
inside the private trust boundary. It is not a secret or a content hash.

Only a clean successful end of stream makes the transfer usable. A short read,
or a change to the opened file's size, mtime, ctime, device or inode detected
by the final descriptor check, returns `DATA_LOSS`, possibly after all data has
already been sent; discard all bytes and retry. A path replacement cannot
redirect an already opened stream. Other I/O errors or deadlines are errors,
not successful partial files. There is no filesystem snapshot: writes can
race reads or evade metadata checks. Before accepting a result, call
`InspectOriginal` for the *same authorized root and ID* and compare its size
and exact mtime, Node-compatible milliseconds and identity token against the
stream header; reject missing, invalid or changed values and enforce the
lease/authorization again. A new client fails closed against an old server
that omits the token. This detects ordinary same-size, same-mtime replacement
and in-place edits, but identities are filesystem/mount-local and metadata
changes can cause safe false rejections. Metadata can also be reused or fail
to reflect content changes, and this reopens the current path without making
the check atomic with result acceptance. Neither fingerprint nor a successful
recheck proves content integrity; use immutable sources or a separately
verified content hash and suitable coordination for stronger guarantees.

The service admits at most eight analysis streams and inspections combined,
independently of existing read slots; excess requests return
`RESOURCE_EXHAUSTED`. Streaming uses a one-message application buffer and
transport flow control. Disconnect cancels the producer. Filesystem operations
and blocked delivery have 30-second deadlines and streams have a 15-minute
total deadline (`DEADLINE_EXCEEDED`); callers should also set their own
deadlines and cancel on revocation. A stuck kernel filesystem operation cannot
be interrupted: its slot remains accounted until the operation actually
finishes, even after timeout or cancellation.

Clients call `ScanLibrary` to stream entries recursively, including directories
and audio files but not the root itself. The service processes bounded directory
pages internally; clients do not manage cursors. A stream error or cancellation
means the scan is incomplete, even if entries were already delivered; never
infer deletions from it. Scans are not snapshots: concurrent filesystem changes
can cause omissions or duplicates. Repeat complete scans and reconcile
cautiously.

Lofty reads supported tags for each advertised format (including ID3, Vorbis
comments, MP4 ilst, RIFF INFO and AIFF text chunks). Tag data is untrusted;
individual tag allocations are capped at 2 MiB, total metadata reads at 8 MiB,
cover art is skipped, and each returned text field is capped at 256 UTF-8 bytes.
Absent, malformed or over-budget tags use the filename as title. The optional
`duration_ms` and `codec` fields are content-derived and absent when unknown;
duration can be an estimate. Raw AAC duration requires traversing ADTS frames
and is omitted if the 65,536-frame bound is exceeded. Range reads have a header then 64 KiB data messages; absent
length reads to EOF, explicit zero length emits only the header, and ranges
beyond EOF are rejected. A file truncated during a read fails the stream. The
service bounds concurrent scans to 16 and file streams to 128, independently,
and returns resource exhaustion instead of queuing beyond those limits.

`ReadArtwork` opens the same descriptor-confined audio files and extracts a
front picture (or the first picture if none is marked front). It checks raster
signatures for PNG, JPEG, GIF and WebP, with a 1 MiB image limit, an 8 MiB
metadata read budget and four concurrent extractions. Empty data means a
successfully parsed file has no image; malformed, unsupported, oversized,
inaccessible or over-budget data is an error, not a missing cover. These
signature checks do not decode or validate complete image files. The signed
worker artwork endpoint uses this only for selected indexed originals; it
does not fall back to public sources. Artist artwork is unavailable.

The backwards-compatible `http` read option resolves a single HTTP byte range
against the same opened, read-only file descriptor used for the stream. Its
header reports 200, 206 or 416, the original size, selected offset and length;
416 and `head_only` have no data messages. Invalid or multipart ranges return
416. Legacy offset/length requests are unchanged and cannot be combined with
the HTTP option. A path replacement after open cannot switch the served file;
in-place modifications by an external writer are not a filesystem snapshot.
The Rust API uses these read options behind its membership-checked playback
endpoint. Stopping indexing does not change the route for already indexed
originals; an unavailable media service returns an error rather than falling
back to unconfined reads.

## Optional MP3 conversion RPC

`ReadMp3(ReadMp3Request { id, http })` is an additive, opt-in building block.
`id` is the same confined
relative identifier as `ReadFile`; `http` is required and has the same `range`
and `head_only` fields. `format` picks MP3 at 192 kbit/s (default) or a small copy for
mobile data: Ogg Opus at 64 kbit/s (`audio/ogg`) or MP3 at 96 kbit/s. On success the stream yields a `FileHeader` followed
by data, with the content type, size, offset, length and HTTP status 200, 206 or
416. HEAD and 416 have no data. Conversion must finish before the header;
errors can therefore appear as gRPC stream errors before any header. Disabled
or unavailable storage/executable returns `UNAVAILABLE`, busy or oversized
output returns `RESOURCE_EXHAUSTED`, timeout returns `DEADLINE_EXCEEDED`, and
invalid/unconvertible or changed input returns an error. Error messages do not
include source paths, FFmpeg diagnostics or credentials.

By default no conversion is configured and the existing read-only service is
unchanged. To opt in, set **both** `MEDIA_MP3_CACHE_DIR` to an absolute path
of an existing private writable directory owned by the service UID (mode 0700,
on a filesystem supporting Linux `O_TMPFILE`), and `MEDIA_MP3_FFMPEG` to the
absolute path of a trusted FFmpeg executable with libmp3lame and libopus. Partial or
invalid directory configuration fails startup. The supplied image does not
include FFmpeg or a writable cache; build a deployment image with a maintained
FFmpeg and explicitly mount a dedicated private writable volume. Keep music
read-only. A missing executable is reported when conversion is requested.

The process-local cache keeps at most 32 unnamed outputs and 2 GiB of output
data across both roots, using least-recently-used eviction of unpinned entries.
It opens and checks the confined source on every request and keys by root
namespace, identifier and source
device, inode, size, mtime and ctime (including nanoseconds); it also holds
the source descriptor to prevent inode reuse while cached. Changes detected
during conversion are rejected rather than cached. Existing readers pin their
output; if space cannot be reclaimed because outputs are pinned, a new
conversion fails with `RESOURCE_EXHAUSTED`. Evicted and process-exit outputs
are automatically deleted; cache contents never survive a restart. Independent
range streams use positional reads, not a shared descriptor offset. Pinned
entries are never evicted, so open reader descriptors cannot escape the cache
budget. Evicted descriptors remain counted until their close finishes. At most
128 file/MP3 streams, including conversion waiters, are admitted by the shared
read limit; there are at most two in-flight identity records. Identifiers and
retained range options are bounded. Source opens and validation use a separate
128-operation limit, including operations still blocked after cancellation.

Up to two conversions run independently of cached deliveries, each with a
512 MiB output cap and a 120-second FFmpeg execution deadline. Thus budget at least 3 GiB plus
filesystem overhead and other volume users: up to 2 GiB retained plus 1 GiB
in flight. Blocking reads and writes retain their accounting while completing,
even if their request is cancelled. Same-identity requests share one in-flight
conversion. A disconnected waiter leaves it running for other waiters; when
the last waiter disconnects, the direct FFmpeg child is killed and reaped,
and the incomplete output is discarded. Linux parent-death signaling also
kills the direct child if the service crashes; reaping an orphan then depends
on the system's init/subreaper. Use an ordinary unprivileged FFmpeg executable,
not a setuid/setgid binary (which can clear that signal). Cached streams do not occupy
conversion slots. Delivery has no deadline here; callers should impose their
own idle/deadline limits. Filesystem opens, validation, eviction/close, and
termination/reaping can stall beyond the FFmpeg deadline; cancellation cannot
interrupt a stuck kernel operation. Their bounded permits and any output bytes
remain accounted until that operation actually finishes. The caller must enforce membership and revocation,
cancel its RPC on revocation, and recheck authorization before HTTP headers;
the media service cannot validate users or sessions.

There is no filesystem snapshot or cross-request validator: source changes
after a header or between range requests can yield inconsistent playback.
Identity checks cannot exclude all races with concurrent external writers.
Seekless pipe input prevents FFmpeg from opening other protocols and paths, but
can make some otherwise playable files (notably some MP4 files) unconvertible.
Allowing the `file` protocol for seekable `/proc/self/fd/0` is unsafe: an HLS
playlist can then cause FFmpeg to open arbitrary local files. Output is
192 kbit/s MP3 with source metadata stripped. No original is modified.

FFmpeg parses hostile media and is not sandboxed by this service: the pipe-only
protocol allowlist and fixed arguments are defense in depth, not isolation.
It runs as the service UID with that UID's filesystem/network privileges; use
a trusted current build, least-privilege read-only mounts, network isolation,
container resource limits and a quota on the dedicated cache volume. FFmpeg
memory/CPU and other filesystem usage are not bounded by the output limit.
Only trusted internal callers may use this unauthenticated RPC.

Set `MINT_MEDIA_TEST_FFMPEG` to an absolute FFmpeg path when running
`cargo test --locked` to exercise real fixture conversion; otherwise that
particular test is skipped.

The HTTP-to-Rust playback integration test requires a disposable PostgreSQL
base database named exactly `mint_library_test`, permission to create databases,
and a built media binary. It refuses to overwrite an existing
`mint_library_test_playback` database and drops the one it creates. With
`MINT_LIBRARY_TEST_DATABASE_URL` and `MINT_MEDIA_TEST_BINARY` set, run from
the repository root:

```
npm exec -w @mint/worker -- tsx --test --test-force-exit src/playback.integration.test.ts
```

The embedded artwork integration test uses the same disposable database and
binary variables:

```
npm exec -w @mint/worker -- tsx --test --test-force-exit src/artwork-media.integration.test.ts
```

Set `MINT_AUDIO_TEST=true` and provide FFmpeg to exercise actual MP3
conversion too. The fixture service binds only to an ephemeral loopback port;
never point the database variable at a real deployment.

The indexing integration test additionally requires an empty, isolated loopback
Redis database 13 in `MINT_INDEX_TEST_REDIS_URL`. It creates and drops its own
unique PostgreSQL database and refuses a nonempty Redis database:

```
npm exec -w @mint/worker -- tsx --test --test-force-exit src/jobs/library-index.integration.test.ts
```
