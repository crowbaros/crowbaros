---
name: crowbaros
description: >
  CrowbarOS system guide for Void Linux with Fulcrum and Lever. Use when working
  with CrowbarOS settings, `crowbar` actions (`crowbar describe`), Void `xbps`
  packages, vendor apps (`crowbar vendor-apps`), preinstalled CLI tools, or
  GitHub (`gh`) and `gnome-keyring` authentication on this machine.
---

# CrowbarOS

CrowbarOS runs on Void Linux (`runit`, `xbps`) with the Fulcrum Wayland
compositor, Lever (`crowbar-lever`), and the `crowbar` CLI.

## Topic guides

Read the matching guide beside this file when needed:

- [`github.md`](github.md) — `gh`, `git` HTTPS credentials, `gnome-keyring` lock state, per-thread Chromium sign-in, and multi-account setup

## System layout

- `/usr/share/crowbaros/` is read-only and owned by root (`recipes/`, `skills/`, `themes/`). Never edit files there; place user overrides under `~/.config/crowbaros/` or `~/.agents/skills/`.
- User configuration lives in `~/.config/crowbaros/` (`lever.json`, `recipes/`, settings).
- Service logs are kept under `/var/log/crowbar-<service>/current` (`svlogd` timestamps).

## OS actions and software

- Run `crowbar describe` (or use Lever's `crowbar` MCP tools) to discover every OS action for windows, apps, settings, services, snapshots, software, and vendor apps.
- Prefer `crowbar` actions over hand-editing system state or invoking privileged tools directly. Acts as root go through CrowbarOS's root helper behind Fulcrum's ask (or YOLO mode).
- Void packages: query with `xbps-query -Rs <name>` and install through `crowbar software` (or `xbps-install`).
- Software not in Void's repositories: check `crowbar vendor-apps list` or install/author a recipe under `~/.config/crowbaros/recipes/` with `crowbar vendor-apps`.

## Preinstalled CLI tools

Beyond `base-minimal`, Base ships `git`, `gh` (`github-cli`), `rg` (`ripgrep`), `fd`, `jq`, `curl`, `python3`, `unzip`, `zip`, `zstd`, `patch`, `rsync`, `tree`, and debugging tools (`strace`, `gdb`, `lsof`, `lspci`, `lsusb`, `perf`).
