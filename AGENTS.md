# Working on Mint

Mint is a self-hosted music service. Rust owns the server, media, catalog, acquisition, analysis, and realtime. React/TypeScript owns the browser; it ships as static assets served by Rust. Keep the browser static. The new Expo listener lives in `apps/mobile` with an independent lockfile.

GitHub Copilot CLI is the team's only agent client. Keep shared guidance here, path-specific guidance in `.github/instructions/`, and reusable skills in `.github/skills/`. Do not add configuration or duplicate instructions for other agent clients.

## Find the owner

- `apps/web`: browser routes, UI, player, and browser request adapters. `packages/client` contains shared client contracts.
- `apps/mobile`: React Native listener for iOS and Android. Use its own npm scripts; keep admin controls in the browser.
- `apps/desktop`: the Windows program around the web build of `apps/mobile`. It has no screens of its own.
- `services/api-rs`, `services/realtime-rs`, `services/mintd-rs`: HTTP APIs, device synchronization, and server composition.
- `services/media-rs`, `services/pipeline-rs`, `services/analysis-rs`, `services/worker-rs`: private media, indexing and acquisition, audio analysis, and optional remote workers.
- `services/catalog-rs`: metadata catalog and its provider clients.
- `services/plugin-rs`: the contract with plugins, on the web or as programs next to Mint. The plugins themselves live elsewhere and are installed from signed sources. Never put one into this repository, or name the address of any but the free music plugin.
- `services/bootstrap-rs`: application database schema and initialization. The catalog has its own schema.
- `services/mint-launcher`, `run-local.sh`, and CI workflows: installation, delivery, and runtime packaging. The launcher is the only supported installation path.

Use `npm run agents -- context "<task>" [paths…]` for contracts and focused validation. After moving, adding, or removing tracked files, run `npm run agents:sync` and `npm run agents:check`.

## Work and validate

- Preserve current browser routes, approved-member playback, explicit acquisition, and admin permissions. Keep credentials and private audio on the server. Provider failures must be distinguishable from empty results.
- Keep original music read-only. Use isolated PostgreSQL databases, Redis namespaces, generated audio, and fictional accounts for tests. Never run schema, reset, or integration fixtures against someone’s installation.
- The application database baseline is for new installs. Changes to schema must also work from an empty PostgreSQL database; do not silently initialize over an incompatible database.
- Validate the changed contract with its Rust crate tests or focused browser tests. Build the static browser and check its route and API boundaries when changing shared browser code. See [`docs/self-hosting.md`](docs/self-hosting.md) for deployment contracts.
- Never deploy or publish without authorization. Use `develop` as the integration base. Do not include passwords, private logs, real media, or local session artifacts in commits.

## Local skills

- [Rust runtime](.github/skills/mint-rust-runtime/SKILL.md) — API, worker, or schema changes.
- [Browser player](.github/skills/mint-browser-player/SKILL.md) — transport, playback, browser UI, and DSP.
- [Fresh install](.github/skills/mint-fresh-install/SKILL.md) — deployment, environment variables, and startup changes.
- [Task tracking](.github/skills/mint-task-tracking/SKILL.md) and [orchestration](.github/skills/orchestrate/SKILL.md) — large or multi-part work.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

| Domain | Covers |
| --- | --- |
| [`desktop`](agents/domains/desktop.md) | The Electron program around the web build of the Expo listener: window, tray, media buttons, kept files, Discord, signed updates and the installer |
| [`mobile`](agents/domains/mobile.md) | iOS and Android listening, mobile navigation, authenticated playback and offline storage |
| [`api-contracts`](agents/domains/api-contracts.md) | Rust API routes, authorization, and browser request and response contracts |
| [`platform`](agents/domains/platform.md) | Mint server composition, fresh database bootstrap, and application statistics |
| [`playback`](agents/domains/playback.md) | Browser transport, queues, audio delivery, DSP, DJ timing, and lyrics |
| [`library`](agents/domains/library.md) | Read-only media indexing, library browsing, and artwork |
| [`collections`](agents/domains/collections.md) | Likes, playlists, shared collections, and discovery shelves |
| [`providers`](agents/domains/providers.md) | Spotify imports, external metadata, and chart browse |
| [`acquisition`](agents/domains/acquisition.md) | Explicit member requests, matching, and Rust acquisition jobs |
| [`analysis`](agents/domains/analysis.md) | Measured DSP, scheduling, leases, and analysis administration |
| [`devices`](agents/domains/devices.md) | Browser device registry, handoff, and playback commands |
| [`workers`](agents/domains/workers.md) | Volunteer acquisition and analysis worker protocol and integration |
| [`realtime`](agents/domains/realtime.md) | WebSocket gateway, Redis events, and browser subscriptions |
| [`web-shell`](agents/domains/web-shell.md) | Static React shell, routes, account screens, and shared UI |
| [`deploy`](agents/domains/deploy.md) | Launcher, Linux installer, standalone releases, and CI |
| [`local-plugins`](agents/domains/local-plugins.md) | The contract Mint shares with its plugins, on the web and as programs on the server |
| [`catalog`](agents/domains/catalog.md) | Catalog storage, search, MusicBrainz ingestion, and music search through plugins |
| [`agent-tooling`](agents/domains/agent-tooling.md) | Ownership map, repository skills, bounded context, and task coordination |
| [`handbook`](agents/domains/handbook.md) | Public setup, product and design guidance, and operator documentation |
| [`mcp`](agents/domains/mcp.md) | Remote Rust Model Context Protocol server and public /api/v1 developer REST API mounted in Mint, exposing member and admin actions, including issue-report triage, to agents and integrations |
| [`wrapped`](agents/domains/wrapped.md) | Yearly listening recap: scheduled build/delivery, story viewer, social sharing and the Top Songs playlist |
| [`mix`](agents/domains/mix.md) | Pages that a plugin draws itself in a sealed frame: the bridge, the kit, the places that open them and their page in the phone app. Mix is the first |

<!-- agents:generated:end -->
