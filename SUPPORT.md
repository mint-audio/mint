# Getting help

**Somebody else runs your Mint?** Ask them first: **Settings → About → Report a problem** goes straight to them. We can't see your server, your account or your music, and can't reset a password.

**You run it yourself?** In this order:

1. Run `~/mint-server/bin/mint doctor`, and look at **Admin portal → Health**. They name most problems.
2. Read [When something goes wrong](docs/troubleshooting.md).
3. Search the [questions](https://github.com/mint-audio/mint/discussions) and [issues](https://github.com/mint-audio/mint/issues?q=is%3Aissue).
4. Ask in [Discussions](https://github.com/mint-audio/mint/discussions). If you are sure that Mint does something wrong, [open an issue](https://github.com/mint-audio/mint/issues/new/choose).

Please add:

- what you did, what you expected and what happened,
- the version: the first line of `mint status`,
- your system, such as Ubuntu 24.04 or WSL 2,
- the last lines of the log that fits: `mint logs mintd`, or `logs/build.log` after a failed update.

**Read what you paste first.** Take out names, addresses, your domain and anything that looks like a key. Never share `config/mint.env` or `config/admin-password`.

For a plugin, ask its maker. Security problems go [another way](SECURITY.md).

Mint is made by a few people in their free time. Answers can take some days, and only the newest version is looked after.
