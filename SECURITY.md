# Security

## Report a problem

Please don't open a public issue. Use [Report a vulnerability](https://github.com/mint-audio/mint/security/advisories/new), which only the maintainers can read. Say what somebody could do, how to repeat it, and which version you used.

We try to answer within a week. Then we fix it, publish a new version, and name you if you like.

Only the newest version gets fixes.

## What Mint protects

- Nobody hears or sees anybody's library without an account that an administrator let in. The one exception is a Jam's link.
- Your original music is only read.
- Passwords are stored as hashes, and keys for other services encrypted.
- Plugins and their updates are only accepted with the key of the source you added.

**Good to know:** a plugin that is a program runs with the rights of Mint. Only add sources you trust. That such a plugin *can* read Mint's files is how it works, and no vulnerability.

## Run it safely

- Reach it over HTTPS from outside your home: [Self-hosting](docs/self-hosting.md).
- Only the web port is meant for others. Keep PostgreSQL, Redis and the other services private, as the launcher sets them up.
- Keep Mint up to date, and [back it up](docs/self-hosting.md#backups).
