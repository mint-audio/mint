# Browser shell and admin (`web-shell`)

Keep browser code static-buildable, accessibility intact, and admin actions enforced by Rust.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Static React shell, routes, account screens, and shared UI.
- **Read before editing:** [DESIGN.md](../../DESIGN.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`api-contracts`](api-contracts.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mcp`](mcp.md), [`mix`](mix.md), [`playback`](playback.md), [`providers`](providers.md), [`realtime`](realtime.md), [`workers`](workers.md), [`wrapped`](wrapped.md)
- **Imported by:** [`acquisition`](acquisition.md), [`analysis`](analysis.md), [`collections`](collections.md), [`devices`](devices.md), [`library`](library.md), [`mix`](mix.md), [`mobile`](mobile.md), [`playback`](playback.md), [`providers`](providers.md), [`workers`](workers.md), [`wrapped`](wrapped.md)
- **Live detail:** `npm run agents -- map web-shell` (exports, line counts, cross-domain import edges).

### Owned files (172)

- `apps/web/` `tsconfig.browser.json`
- `apps/web/scripts/` `build-static.mjs`, `draw-looks.py`
- `apps/web/src/browser/` `admin-accounts-api.ts`, `admin-accounts-state.ts`, `admin-accounts.test.tsx`, `admin-accounts.tsx`, `admin-pages.tsx`, `album-saves.ts`, `app.tsx`, `assistant.tsx`, `auth-actions.ts`, `auth-api.ts`, `billing.tsx`, `blend-api.ts`, `blend-pages.tsx`, `blend-state.test.ts`, `blend-state.ts`, `blend-store.ts`, `blend-ui.tsx`, `connect.tsx`, `connected-apps.tsx`, `features.test.tsx`, `find-music.ts`, `globals.css`, `health-admin.tsx`, `health.tsx`, `help-admin.tsx`, `home-api.ts`, `home.test.tsx`, `home.tsx`, `infinite-pages.tsx`, `install-app.test.tsx`, `jam-api.ts`, `jam-context.ts`, `jam-host.tsx`, `jam-join.tsx`, `jam-panel.tsx`, `jam-qr.tsx`, `jam-state.test.ts`, `jam-state.ts`, `jam-visitor.tsx`, `join-alerts.ts`, `landing.css`, `later.tsx`, `legal.tsx`, `library-menu.tsx`, `library-rail.test.ts`, `library-rail.ts`, `link.tsx`, `links-admin.test.tsx`, `links-admin.tsx`, `login-form.tsx`, `look-parts.tsx`, `looks.css`, `main.tsx`, `mixes.tsx`, `more-admin.tsx`, `music-video.test.ts`, `music-video.ts`, `navigation.ts`, `open-in-app.tsx`, `other-apps.test.ts`, `other-apps.tsx`, `people.tsx`, `plans-admin.tsx`, `plans.tsx`, `plugin-hint.tsx`, `profiles.test.tsx`, `profiles.tsx`, `public-home.tsx`, `reports-admin.tsx`, `request-access.tsx`, `request-form.tsx`, `rich-text.tsx`, `routes.ts`, `server-health.ts`, `settings.tsx`, `song-admin.test.ts`, `song-admin.tsx`, `song-row.tsx`, `song-sources.test.tsx`, `song-sources.tsx`, `song-versions.test.tsx`, `song-versions.tsx`, `sources-admin.tsx`, `sources-versions.tsx`, `sources.test.tsx`, `sources.ts`, `stem.test.tsx`, `stem.tsx`, `support.tsx`, `themes.tsx`, `use-copy.ts`
- `apps/web/src/browser/features/` `actions.tsx`, `admin.tsx`, `api.ts`, `artist.tsx`, `bell.tsx`, `blocks.tsx`, `companion.tsx`, `form.tsx`, `home.tsx`, `icons.tsx`, `load.ts`, `page.tsx`, `panel.tsx`, `picture.tsx`, `places.tsx`, `said.tsx`, `settings.tsx`, `songs.tsx`, `surface.tsx`
- `apps/web/src/components/` `form.tsx`, `install-app.tsx`, `logo.tsx`
- `apps/web/src/components/app/` `action-menu.tsx`, `feature-card.tsx`, `jam-button.tsx`, `jam-reactions.tsx`, `lyric-card-dialog.tsx`, `page-wash.tsx`, `player-keys.ts`, `reorder.tsx`, `report-issue.tsx`, `save-queue.tsx`, `search-extras.tsx`, `sidebar-nav.tsx`, `song-origin.tsx`, `song-shape.tsx`
- `apps/web/src/components/ui/` `confirm-dialog.tsx`, `interactive.tsx`, `primitives.tsx`, `toast.tsx`
- `apps/web/src/lib/` `app-routes.ts`, `browser-actions.ts`, `cast.ts`, `copy-text.ts`, `covers.ts`, `described-artist.ts`, `format.ts`, `game-pack.ts`, `id.ts`, `issue-report-client.ts`, `issue-report-model.ts`, `jam-bridge.ts`, `look.ts`, `outage.ts`, `play-along.ts`, `recent.ts`, `save-file.ts`, `share-link.ts`, `share-picture.ts`, `shortcuts.ts`, `theme.ts`
- `apps/web/tests/` `browser-analysis-admin.test.ts`, `browser-app-page.e2e.mjs`, `browser-features.e2e.mjs`, `browser-origin.e2e.mjs`, `described-artist.test.ts`, `device-name.test.ts`, `likes-store.test.ts`, `outage.test.ts`, `public-home.test.ts`, `recent.test.ts`, `remote-queue.e2e.mjs`, `routes.test.ts`, `server-health.test.ts`, `shortcuts.test.ts`, `sound-settings.test.ts`, `static-browser.e2e.mjs`, `static-browser.test.ts`

### Validate

Owned tests: 28.

```bash
npm run typecheck -w @mint/web
npm exec -w @mint/web -- tsx --test --test-force-exit src/browser/admin-accounts.test.tsx src/browser/blend-state.test.ts src/browser/features.test.tsx src/browser/home.test.tsx src/browser/install-app.test.tsx src/browser/jam-state.test.ts src/browser/library-rail.test.ts src/browser/links-admin.test.tsx src/browser/music-video.test.ts src/browser/other-apps.test.ts src/browser/profiles.test.tsx src/browser/song-admin.test.ts src/browser/song-sources.test.tsx src/browser/song-versions.test.tsx src/browser/sources.test.tsx src/browser/stem.test.tsx tests/browser-analysis-admin.test.ts tests/described-artist.test.ts tests/device-name.test.ts tests/likes-store.test.ts tests/outage.test.ts tests/public-home.test.ts tests/recent.test.ts tests/routes.test.ts tests/server-health.test.ts tests/shortcuts.test.ts tests/sound-settings.test.ts tests/static-browser.test.ts
npm run build
```

<!-- agents:generated:end -->
