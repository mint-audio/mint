---
name: mint-browser-player
description: Change Mint's static browser, playback transport, audio processing, or device controls.
---

# Mint browser player

Start at `apps/web/src/browser` for routes and `apps/web/src/lib/native-player.ts` for local transport. Use shared client contracts instead of inventing a second API. Browser code must run without a Next.js or Node server.

- Keep the player mounted across navigation, restore saved queues paused, and isolate state per account.
- Cover races with navigation, seeks, pauses, interrupted loads, or device handoff before changing shared transport.
- Keep audio, lyrics, and optional DJ commentary failures separate from ordinary song playback. Do not change acquisition when editing the mix.
- Test browser behavior with generated media or mocked HTTP and WebSocket responses. Run the static build to catch server-only imports.
