# Agent tooling (`agent-tooling`)

Generate the routing table and ownership cards from the manifest and keep private task artifacts out of tracking.

<!-- agents:generated:start — do not edit below; run `npm run agents:sync` -->

## Generated map

- **Scope:** Ownership map, repository skills, bounded context, and task coordination.
- **Read before editing:** [agents/working-at-scale.md](../working-at-scale.md), [agents/orchestration.md](../orchestration.md).
- **Imports from:** none
- **Imported by:** none
- **Live detail:** `npm run agents -- map agent-tooling` (exports, line counts, cross-domain import edges).

### Owned files (57)

- `.github/instructions/` `acquisition.instructions.md`, `agent-tooling.instructions.md`, `analysis.instructions.md`, `api-contracts.instructions.md`, `catalog.instructions.md`, `collections.instructions.md`, `deploy.instructions.md`, `desktop.instructions.md`, `devices.instructions.md`, `handbook.instructions.md`, `library.instructions.md`, `local-plugins.instructions.md`, `mcp.instructions.md`, `mix.instructions.md`, `mobile.instructions.md`, `platform.instructions.md`, `playback.instructions.md`, `providers.instructions.md`, `realtime.instructions.md`, `web-shell.instructions.md`, `workers.instructions.md`, `wrapped.instructions.md`
- `.github/skills/mint-browser-player/` `SKILL.md`
- `.github/skills/mint-fresh-install/` `SKILL.md`
- `.github/skills/mint-rust-runtime/` `SKILL.md`
- `.github/skills/mint-task-tracking/` `SKILL.md`
- `.github/skills/orchestrate/` `SKILL.md`
- `agents/` `domains.json`, `local-memory.md`, `orchestration.md`, `working-at-scale.md`
- `agents/domains/` `README.md`, `acquisition.md`, `agent-tooling.md`, `analysis.md`, `api-contracts.md`, `catalog.md`, `collections.md`, `deploy.md`, `desktop.md`, `devices.md`, `handbook.md`, `library.md`, `local-plugins.md`, `mcp.md`, `mix.md`, `mobile.md`, `platform.md`, `playback.md`, `providers.md`, `realtime.md`, `web-shell.md`, `workers.md`, `wrapped.md`
- `scripts/agents/` `cli.mjs`, `lib.mjs`, `lib.test.mjs`

### Validate

Owned tests: 1.

```bash
node --test scripts/agents/lib.test.mjs
npm run test:agents
npm run agents:check
```

<!-- agents:generated:end -->
