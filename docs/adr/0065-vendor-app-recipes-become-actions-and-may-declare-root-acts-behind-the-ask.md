# Vendor app recipes become OS actions and may declare root acts behind one ask

**Status:** proposed on December 5, 2026. It amends [ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md) and builds on [ADR 0049](0049-every-act-has-a-name-and-the-person-and-the-agent-call-the-same-one.md) and [ADR 0054](0054-the-root-helper-acts-on-fulcrums-word-and-fulcrum-draws-every-ask.md).

[ADR 0040](0040-a-recipe-installs-a-vendor-app-from-its-vendors-own-release.md) shipped `crowbar-install` before the OS actions library (`libs/crowbar-actions`), Base's root helper (`crowbar-root-helper`), and Fulcrum's ask existed, so vendor apps could neither be driven as typed OS actions by the Agent and Packages nor declare explicit root prerequisites behind an ask.

## The decision

- **Vendor apps move into `libs/crowbar-actions` as typed OS actions.** `vendor-apps list`, `vendor-apps show`, `vendor-apps save`, `vendor-apps install`, `vendor-apps remove`, and `vendor-apps update` are part of `crowbar describe`. Lever exposes them on its `crowbar` MCP server with no per-action code, and Packages (`apps/software`) lists and installs vendor apps directly through `crowbar_actions::vendor_apps`.
- **`crowbar-install` stays as a thin CLI face.** Built as a second binary target in `libs/crowbar-actions` and installed at `/usr/local/bin/crowbar-install`, it keeps working for existing scripts, lab checks, and people at a terminal or over SSH. Shipped recipes live in `libs/crowbar-actions/recipes/` and install to `/usr/share/crowbaros/recipes/`.
- **Recipes are created and validated through `vendor-apps save`.** A person or the Agent creates or updates `~/.config/crowbaros/recipes/<name>.toml` through `vendor-apps save` (from a typed `recipe` object whose schema is published by `crowbar describe`, or from raw `toml`, with optional `check_release = true` to verify the upstream release, asset, and SHA-256 before writing).
- **What runs as the person runs as the person; what needs root goes behind one ask.** Recipes without `[root]` (including all four shipped recipes) run entirely as the person with no root helper call and no ask. A recipe may optionally declare `[root]` (`packages` for Void XBPS prerequisites and `[[root.install]]` / `[[root.remove]]` explicit `argv`+`cwd` commands, never shell strings). All root install acts for a recipe are sent to Base's root helper as one ordered batch behind one Fulcrum ask before anything is downloaded or changed in home; a refusal runs nothing. Recorded `root_remove` commands likewise run behind one ask before anything in home is removed.

## Consequences

- Asking the Agent to install a vendor app with a shipped recipe (such as `claude-code`, `codex`, `google-chrome`, or `t3-code`) uses `vendor_apps_list` and `vendor_apps_install` directly. Asking for an app without a recipe lets the Agent author and verify a recipe with `vendor_apps_save` and then install it the same way.
- Lever runs non-root `crowbar` OS actions off its main event loop with a 170-second timeout (matching the in-turn root wait inside the MCP bridge's 210-second limit) so downloads and recipes waiting on a Fulcrum ask neither time out at 10 seconds nor stall the Agent's surface.
- `crowbar-install/` as a separate Cargo project is retired; its unit tests, integration tests, and recipes run under `libs/crowbar-actions` in CI.
