# Realtime gateway (`realtime`)

Use short-lived tickets and revalidate account access. Keep private events out of shared channels. Web and phone share `packages/client/src/live-socket.ts`, which relies on the gateway answering a text `ping`.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** WebSocket gateway, Redis events, and browser subscriptions.
- **Read before editing:** this card.
- **Imports from:** [`acquisition`](acquisition.md)
- **Imported by:** [`acquisition`](acquisition.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mobile`](mobile.md), [`playback`](playback.md), [`providers`](providers.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map realtime` (exports, line counts, cross-domain import edges).

### Owned files (14)

- `apps/web/src/components/` `realtime.tsx`
- `packages/client/src/` `live-socket.ts`
- `packages/client/tests/` `live-socket.test.ts`
- `packages/core/src/` `events.ts`
- `services/realtime-rs/` `.gitignore`, `Cargo.lock`, `Cargo.toml`, `README.md`
- `services/realtime-rs/src/` `bounded_redis.rs`, `lib.rs`, `main.rs`
- `services/realtime-rs/tests/` `process.rs`, `tls.rs`
- `services/realtime-rs/tests/fixtures/` `node-ticket.mts`

### Validate

Owned tests: 1.

```bash
npm run typecheck -w @mint/web
npm run typecheck -w @mint/client
npm exec -w @mint/client -- tsx --test tests/live-socket.test.ts
npm run typecheck -w @mint/core
cargo test --locked --manifest-path services/realtime-rs/Cargo.toml
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
