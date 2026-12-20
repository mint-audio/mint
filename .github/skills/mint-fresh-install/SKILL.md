---
name: mint-fresh-install
description: Update Mint's launcher, standalone installer, CI, or environment configuration.
---

# Mint fresh install

Trace a new setting from its documented default to the launcher configuration and the service that reads it. Do not document optional providers as required or commit a filled environment file.

- Start with empty PostgreSQL and Redis on disposable storage. Check initialization, readiness, and repeat startup.
- Keep PostgreSQL, Redis, media RPC, and secrets private. Give the media service read-only access to originals.
- Check the install script and launcher tests. Verify that Caddy routes distinguish static files, API requests, and realtime upgrades.
- Test the launcher only under an isolated Mint home. Never delete or overwrite another installation to verify a fresh start.
