# Pages of plugins (`mix`)

> Pages that a plugin draws itself, in a sealed frame: the bridge, the kit, the places that open them, and their page in the phone app. Mix is the first and the model.

## Boundaries

- Mint has the frame, the bridge and the places. What is in a page is the plugin's, which lives elsewhere. The phone app shows Mint's web page with the same frame (`apps/mobile/src/features/apps`); there is no second way to draw one.

## Invariants

- The frame is `sandbox="allow-scripts"` and never gets `allow-same-origin`. Everything that comes out of it is read by `app-page.ts` before Mint does anything. Rights to songs and playlists are checked by Mint, never left to a plugin. Without the plugin there is no trace of it.
- `/app/mix`, `/api/player/mixes…` and `/api/app-auth/studio` without `to` go on working for apps that are already installed.

## Entry points and gotchas

- Start with section 12 of `docs/feature-plugins.md`, then `packages/client/src/plugin-kit.ts` and `apps/web/src/browser/features/apps.ts`. Plugins have a copy of the kit, so old ones have to go on working.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Pages that a plugin draws itself in a sealed frame: the bridge, the kit, the places that open them and their page in the phone app. Mix is the first.
- **Read before editing:** [docs/feature-plugins.md](../../docs/feature-plugins.md), [docs/mix.md](../../docs/mix.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`library`](library.md), [`mobile`](mobile.md), [`playback`](playback.md), [`web-shell`](web-shell.md), [`wrapped`](wrapped.md)
- **Imported by:** [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`mobile`](mobile.md), [`playback`](playback.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map mix` (exports, line counts, cross-domain import edges).

### Owned files (20)

- `apps/mobile/src/features/apps/` `AppStage.tsx`, `bridge.ts`, `stage.ts`
- `apps/mobile/tests/` `appBridge.test.mjs`
- `apps/web/src/browser/features/` `app-bar.tsx`, `app-frames.tsx`, `app-page.tsx`, `apps.ts`, `in-app.tsx`, `inside.ts`, `shelf.tsx`
- `docs/` `mix.md`
- `packages/client/src/` `app-page.ts`, `plugin-kit.ts`
- `services/api-rs/src/plugins/feature/` `app.rs`, `app_tests.rs`, `library.rs`, `mixes.rs`
- `services/bootstrap-rs/migrations/` `0033_mixes.sql`
- `services/source-rs/src/` `web.rs`

### Validate

Owned tests: 1.

```bash
npm run typecheck -w @mint/web
npm run typecheck -w @mint/client
node --test apps/mobile/tests/appBridge.test.mjs
cargo test --manifest-path services/api-rs/Cargo.toml --lib plugins::feature
npm --prefix packages/client test
npm --prefix apps/web test
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).
> Schema changes require validation against disposable PostgreSQL databases. Do not rewrite applied migrations.

<!-- agents:generated:end -->
