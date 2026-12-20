# Working across domains

`npm run agents -- context "<request>" [paths…]` returns the owning domains, reads, and relevant commands. `owner <path>` resolves one path; `affected` lists owners of the current changes. The path manifest is the source of truth. Update it when files move and regenerate cards, the routing table, and `.github/instructions` with `npm run agents:sync`.

For large work, assign non-overlapping scopes. Establish shared HTTP, schema, and browser contracts before implementing consumers. Use one writer for each lockfile and for the domain manifest. Integrate and verify the combined result; a green workstream is not a green release. See [orchestration](orchestration.md).
