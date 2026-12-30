# Signed sources of plugins

What the launcher (`services/mint-launcher`) and the volunteers' program (`services/worker-rs`) both do
with a source of plugins: read its signed list, remember its key, choose a version, and check and unpack
a package. [docs/plugins.md](../../docs/plugins.md#sources) describes it for people.

- `address.rs`: where a source is, and how it is shown without its password
- `list.rs`: `mint-source.json`, its signature, and versions by platform
- `store.rs`: the sources somebody agreed to, kept in one file that only its user can read
- `package.rs`: what is installed, choosing a version, and unpacking it
- `manifest.rs`: `plugin.json`
- `feature.rs`: what a plugin that is a feature asks for, and the sentences people read
- `link.rs`: what Mint offers to plugins that connect it with other apps, and what such a plugin asks for
- `packs.rs`: the large files of a feature: which fit this computer, checking and unpacking them

It downloads nothing by itself: whoever uses it brings a `Fetch`. That one follows redirects from
`https` only to `https`, and never shows an address in an error, as it can hold a password. It also has
to hold a lock of its own while it changes the files.

`cargo test --locked` needs nothing from outside. It builds on Linux, macOS and Windows.
