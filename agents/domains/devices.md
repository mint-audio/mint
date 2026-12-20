# Devices (`devices`)

A transfer stops its source only after destination confirmation. Reject stale, foreign, or expired commands.

`POST /api/devices/{id}/revoke` also deletes the device's session, except when it is the caller's own. `POST /api/browser-auth/sign-out-others` ends every other session, listed or not.

A device with `along: true` copies another one: never choose it as the playing device or move playback away from it. Cast links (`/api/player/cast/...`) carry no sign-in, so keep them to one song and tied to the session that made them.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Browser device registry, handoff, and playback commands.
- **Read before editing:** [docs/devices.md](../../docs/devices.md) (UI: also check desktop and phone layouts per DESIGN.md).
- **Imports from:** [`api-contracts`](api-contracts.md), [`playback`](playback.md), [`realtime`](realtime.md), [`web-shell`](web-shell.md)
- **Imported by:** [`mobile`](mobile.md), [`playback`](playback.md), [`web-shell`](web-shell.md)
- **Live detail:** `npm run agents -- map devices` (exports, line counts, cross-domain import edges).

### Owned files (8)

- `apps/web/src/browser/` `devices.tsx`
- `apps/web/src/components/app/` `account-playback.tsx`
- `apps/web/src/lib/` `account-playback.ts`, `device-client.ts`, `device-name.ts`
- `apps/web/tests/` `multi-device-seek.e2e.mjs`
- `docs/` `devices.md`
- `packages/core/src/` `devices.ts`

### Validate

No owned automated tests; add focused tests with behavior changes.

```bash
npm run typecheck -w @mint/web
npm run typecheck -w @mint/core
```

> Changing owned `packages/*` files affects every consumer: run root `npm run typecheck` (`npm run agents -- affected` does this automatically).

<!-- agents:generated:end -->
