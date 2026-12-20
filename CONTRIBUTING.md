# Helping with Mint

Thank you for looking. Ideas, reports, better words and code are all welcome.

## Ask, report, suggest

- **A question, or something doesn't work on your server:** [Support](SUPPORT.md) says where.
- **A mistake in Mint:** [report it](https://github.com/mint-audio/mint/issues/new/choose). Look whether somebody already did.
- **An idea:** start a [discussion](https://github.com/mint-audio/mint/discussions) before you write much code, so nobody builds something that won't fit.
- **A security problem:** never in public. See [Security](SECURITY.md).

## Change something

1. Fork the repository and make a branch from `develop`.
2. Change one thing. Small pull requests are looked at sooner.
3. Add or change a test that fails without your change.
4. Run what fits your change, below.
5. Open a pull request to `develop`. Say what was wrong or missing, what you did, and how you tried it. Add a picture if it can be seen, on a wide and on a phone's screen.

### What you need

Linux or WSL 2, Node.js 22 or newer, [Rust](https://rustup.rs), a C compiler, FFmpeg, PostgreSQL 15 or newer and Redis 6 or newer. An installed Mint already has them.

```sh
git clone https://github.com/mint-audio/mint && cd mint
ONNXRUNTIME_NODE_INSTALL_CUDA=skip npm ci
```

### What to run

| You changed | Run |
| --- | --- |
| The browser, `apps/web` or `packages` | `npm run typecheck && npm test && npm run build` |
| The phone or Windows app | `npm ci` once, then `npx tsc --noEmit` and `npm test`, in `apps/mobile` |
| A service | `cargo test --locked` in its folder. Tests that need a database say which one |
| The installer | `node --test deploy/local/run-local.test.mjs` |
| Added, moved or removed files | `npm run agents:sync && npm run agents:check` |

To try your change as a whole server, beside a real one and without touching it:

```sh
MINT_HOME=~/mint-try ./run-local.sh
```

**Never test against a server that people use.** Make up the names and accounts, and use music you may share.

### Where things are

| Folder | What |
| --- | --- |
| `apps/web` | Mint in the browser |
| `apps/mobile` | The Android and iPhone app. `apps/desktop` wraps it for Windows |
| `packages/client`, `packages/core` | What the apps share |
| `services/mintd-rs` | Puts the services together; `api-rs` is the API, `realtime-rs` the live connection |
| `services/media-rs`, `pipeline-rs`, `analysis-rs`, `catalog-rs` | Files, downloads, measuring, descriptions |
| `services/mint-launcher` | Installs, starts and updates a server |
| `services/plugin-rs`, `source-rs` | What plugins and their sources agree on |

[PRODUCT.md](PRODUCT.md) says what Mint is, [DESIGN.md](DESIGN.md) how it looks, and [AGENTS.md](AGENTS.md) has the rules for each part. They hold for people and for coding agents.

### What we don't take

- Plugins in this repository. They live in their own: [Writing a plugin](docs/writing-plugins.md).
- Ways around copy protection or a service's rules.
- Music, pictures or fonts without a license that allows sharing them.

By sending a change you agree that it comes under Mint's [MIT license](LICENSE), and that you may give it.

Be kind. The [code of conduct](CODE_OF_CONDUCT.md) holds everywhere here.
