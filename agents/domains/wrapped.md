# Mint Wrapped (`wrapped`)

> Yearly listening recap: scheduled build/delivery, story viewer, social sharing and the Top Songs playlist.

## Boundaries

- Owns the Wrapped schedule, report building and delivery, the story viewer, slide export and the admin tab. Never delivers before the configured date or overwrites a delivered report.

## Invariants

- Window is Jan 1–Nov 15 UTC, build from Nov 16, deliver Dec 2; the admin switch disables only the automatic run.
- "Your listening" (`GET /api/music/recap`) uses the same `report()` for a month or the year; don't add a second recap.

## Entry points and gotchas

- `docs/wrapped.md`, then `services/api-rs/src/wrapped.rs` and `packages/client/src/wrapped.ts`.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Yearly listening recap: scheduled build/delivery, story viewer, social sharing and the Top Songs playlist.
- **Read before editing:** [docs/wrapped.md](../../docs/wrapped.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`mobile`](mobile.md), [`playback`](playback.md), [`web-shell`](web-shell.md)
- **Imported by:** [`api-contracts`](api-contracts.md), [`library`](library.md), [`mix`](mix.md), [`mobile`](mobile.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map wrapped` (exports, line counts, cross-domain import edges).

### Owned files (12)

- `apps/mobile/src/features/discover/` `Wrapped.tsx`
- `apps/web/src/browser/` `recap.tsx`, `wrapped-admin.tsx`, `wrapped-api.ts`, `wrapped-model.test.ts`, `wrapped-share.ts`, `wrapped-sound.ts`, `wrapped.tsx`
- `docs/` `wrapped.md`
- `packages/client/src/` `wrapped.ts`
- `services/api-rs/src/` `wrapped.rs`
- `services/bootstrap-rs/migrations/` `0010_wrapped.sql`

### Validate

Owned tests: 1.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit src/browser/wrapped-model.test.ts
npm run typecheck -w @mint/client
cd apps/web && npx tsx --test src/browser/wrapped-model.test.ts
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).
> Schema changes require validation against disposable PostgreSQL databases. Do not rewrite applied migrations.

<!-- agents:generated:end -->
