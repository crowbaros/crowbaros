# Installing Antigravity from Lever Settings

On December 12, 2026 UTC, a displayless check of Lever Settings installed
Google's Antigravity CLI 1.5.29. Lever found it again after a restart with
`~/.local/bin` outside the instance's `PATH`.

## Setup

A temporary driver used the [Settings state](../../apps/lever-settings/src/state/install.rs)
and [live backend](../../apps/lever-settings/src/backend.rs) against a
separate Lever service. Bubblewrap provided a temporary home, settings,
runtime directory and sockets. The desktop keyring was unavailable.
The installer used the [shipped recipe](../../libs/crowbar-actions/recipes/antigravity-cli.toml)
and Google's release manifest. No sign-in or Model request ran.

## Results

- With `agy` on `PATH`, Lever found the program while the instance was
  off. Settings offered no install.
- With the system copy hidden, Settings reported **Off, not installed**.
  The confirmation named Google's manifest source and required no root
  actions. The installer reported a matching SHA-512 and linked
  `~/.local/bin/agy`.
- Settings selected that link, preserved the instance's `PATH` and
  switched Antigravity on. The refreshed state was **Installed** with
  **Sign in** available. Lever and `agy --version` both reported 1.5.29.
  Restarting Lever preserved the program and state.
- `crowbar vendor-apps remove antigravity-cli` removed the link and the
  app folder. In a separate home an unrelated file at the link path
  blocked installation. Its contents were intact, the instance stayed off
  with `agy` selected, and Settings offered Install again.

The check covered the Settings logic and service calls. It did not draw
the window or boot Base. See the [signed-in checks](antigravity-authenticated-2026-12-12.md)
for turns with CLI 1.5.28.
