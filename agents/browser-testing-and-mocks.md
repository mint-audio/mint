# Browser testing and mocks

Build the static browser with `npm run build`. Use the focused tests under `apps/web/tests` and mocked browser acceptance scripts for navigation, player continuity, and permissions. When a script expects Playwright, install the browser and supply the package entry via `MINT_E2E_PLAYWRIGHT` as documented in its setup.

Use fictional accounts, generated audio, and isolated fixtures. A mocked browser route does not establish that Rust or an external provider serves it. Pair browser tests with focused Rust contract tests for changed endpoints.

## The static browser

The launcher builds the browser to static files and `mintd` serves them. `npm run build` from the repository root writes `apps/web/dist/index.html` and hashed files in `apps/web/dist/assets/`. Set `MINT_STATIC_OUTPUT` to a folder of your own to build without replacing those; use the same path as `MINT_E2E_DIST` for browser tests.

- Typecheck: `npm run typecheck -w @mint/web`. Route tests: `npm exec -w @mint/web -- tsx --test --test-force-exit tests/static-browser.test.ts`.
- With `MINT_E2E_PLAYWRIGHT=/path/to/playwright/index.mjs`, after a build: `browser-origin.e2e.mjs` reproduces WebKit's origin rejection and checks sign-in, cookies, sign-out and account requests (needs `playwright install webkit`); `static-collections.e2e.mjs` runs the browser against mocked HTTP and WebSocket answers; `browser-analysis-admin.e2e.mjs` and `browser-acquisition-admin.e2e.mjs` test those admin pages the same way. All are in `apps/web/tests`.

What the server and the browser rely on:

- The server serves the files from the same origin as `/api`, returns the shell for browser routes, and never for missing `/api/` paths or missing files. Account APIs and private answers are never kept in shared caches.
- Sessions are same-origin HTTP-only cookies. Changes send JSON and the server checks its configured origin. API fetches use `cors` mode with relative URLs and no redirects, so WebKit still sends `Origin` when privacy settings hide the referrer. Don't switch them to `same-origin` or loosen the server's check.
- No server settings or private configuration go into the files. The browser keeps no songs; what the old browser downloads left is removed when Mint opens.
- Members connect to `/ws` with a fresh `/api/realtime/ticket`; guest pages open no realtime connection. The proxy sends both to the realtime service.
- Queues belong to the server and keep playlist order and duplicates. Playback uses measured analysis for normalization and Smart Fades. Browsing never queues a download, and a source that can't answer is shown apart from an empty list. Admin retries never overwrite newer jobs or files that already play.
