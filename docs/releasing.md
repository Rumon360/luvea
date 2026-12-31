# Making a release

1. Set the new version in `Cargo.toml`, then run `cargo check` so `Cargo.lock` follows.
2. Write `docs/releases/<version>.md`. Luvea shows its **What's new** part to people who update, so keep that heading and use short points.
3. Commit, then push a tag such as `v0.3.0`.

GitHub then tests Luvea, builds both installers, signs the list of their hashes and publishes the release.

## The update key

Luvea installs an update only if it is signed with the project's private key. The public half is `crates/luvea/assets/update-key.pub.pem` and is built into Luvea.

The private half is **not** in this repository. GitHub reads it from a secret named `UPDATE_KEY`, set under **Settings → Secrets and variables → Actions**. Without the secret, publishing stops and says so.

- **Keep a copy somewhere safe.** If the key is lost, the Luvea people already have can't accept updates any more, and they would have to download the next version themselves.
- **Never share it.** Whoever has it, and can change this repository's releases, can send any program to everyone who uses Luvea.
