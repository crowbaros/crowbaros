# CrowbarOS

**Quiet surface. Sharp mind.**

CrowbarOS is a small operating system on Void Linux with an agent built into it.
A person installs a bare desktop: our own compositor, a shell, a handful of
default apps, and the Agent. The Agent is part of the OS, one gesture away from
anywhere, and out of the way until the person asks.

## Start here

1. [Vision](docs/VISION.md): the plan of record.
2. [Glossary](GLOSSARY.md): the words this project uses, and the ones it avoids.
3. [Architecture guide](docs/architecture.md): how it is built, and where a
   change goes.
4. [Design system](DESIGN.md), [product brief](PRODUCT.md), and
   [craft guide](docs/design-craft.md): how CrowbarOS looks, what its
   interfaces must do, and the UI craft defaults to follow.

## Status

CrowbarOS started again on November 17, 2026.
The substrate vision before it is archived, and its code is at the
[`substrate-final`](https://github.com/crowbaros/crowbaros/tree/substrate-final) tag.

| Area | State |
| --- | --- |
| Base | Being rebuilt as plain Void with the desktop on it, built without root, booted under UEFI, in [`base/`](base/) |
| Compositor | Our own, named Fulcrum, built in [`compositor/`](compositor/), written from the ground up with Smithay as its reference. The desktop runs on it |
| Shell, Editor, Files, Monitor, Viewer, Calculator, Theme Studio, Studio Settings, and Lever Settings | The desktop on Base, with separate runit services and saved appearance, booted under UEFI by the desktop check. [Earlier lab record](docs/development/void-desktop-smoke-2026-11-15.md), [apps](apps/) |
| Brand and design system | Approved. [Brand kit](docs/branding/), [DESIGN.md](DESIGN.md) |
| The Agent | Super+L brings up the Agent's surface, a drawer the [shell](apps/shell/README.md) draws, and Fulcrum serves desktop context on its agent socket. Base bundles OpenCode, and [Lever](lever/README.md) (`crowbar-lever`) runs from boot as the person, drives `opencode acp` on demand over ACP v1, provides desktop context only for explicit requests, keeps the record of every thread in SQLite, and serves the drawer on its surface socket and [`crowbar-agent`](lever/client/README.md) on its person socket. See the [vision](docs/VISION.md#the-agent) |

[Hone](docs/development/hone-plan.md) is the plan for testing what helps
the Agent do its work. The first investigation is code review.

## Repository map

| Path | Contents |
| --- | --- |
| [`base/`](base/) | Plain Void Linux with the desktop on it, built without root, that boots under UEFI in a VM or [on a real machine](base/HARDWARE.md) |
| [`apps/`](apps/) | The GPUI interfaces include the desktop shell, Editor, Files, Monitor, Viewer, Calculator, Theme Studio, [Transfer](apps/transfer/README.md), Studio Settings, Packages, and Lever Settings |
| [`libs/`](libs/) | Shared libraries: [`crowbar-actions`](libs/crowbar-actions/README.md) (OS actions library, `crowbar describe`, the vendor-app recipe model and shipped recipes in `recipes/`, and event-driven setting watchers), with the `crowbar` command in [`crowbar-actions/cli`](libs/crowbar-actions/cli/README.md), [`crowbar-vendor-apps`](libs/crowbar-vendor-apps/README.md) (the vendor-app installer engine, which the `crowbar` command, Packages, and Lever Settings link), [`crowbar-theme`](libs/crowbar-theme/README.md) (pure Rust palettes, WCAG contrast, store, config renderers), [`crowbar-ui`](libs/crowbar-ui/README.md) (GPUI bundled fonts, `UiPalette`, `ThemeWatcher`, `TextBuffer`/`TextInput`, `DraftGuard`, `FocusPool`, `gpui-component` theme sync, and `DESIGN.md` primitives), [`crowbar-fs`](libs/crowbar-fs/README.md) (private atomic XDG config writes, FIFO-safe bounded `O_NONBLOCK` readers, `file://` URI decoding, and the one inotify wrapper), [`crowbar-markup`](libs/crowbar-markup/README.md) (raster annotations, editing gestures and region selection), [`crowbar-calc`](libs/crowbar-calc/README.md) (shared math evaluator), [`crowbar-spelling`](libs/crowbar-spelling/README.md) (editable prose and word boundaries), [`crowbar-ipc`](libs/crowbar-ipc/README.md) (framed JSON, monotonic deadline streams, bounded line RPC, `SO_PEERCRED`, the thread control group contract, and the root helper's wire contract), and [`crowbar-protocol`](libs/crowbar-protocol/README.md) (the desktop's wire contracts: Lever's typed protocol, the launcher service's requests, the notification link, and the action catalog) |
| [`compositor/`](compositor/) | Fulcrum, the Wayland compositor: its own Cargo project, with its own CI workflow |
| [`lever/`](lever/) | [Lever](lever/README.md) (`crowbar-lever`), the Rust service that runs from boot as the person, speaks ACP v1 to a harness, and keeps every thread's record; its scripted ACP stub harness (`crowbar-stub-harness`); and [`lever/client/`](lever/client/README.md) (`crowbar-agent`) |
| [`lab/`](lab/) | The Void lab: the compositor check and the desktop check, both on Base's image |
| [`third_party/gpui/`](third_party/gpui/patches/README.md) | Our copy of GPUI, which every interface builds on: the [patches](third_party/gpui/patches/README.md) to `gpui-pre`, and the script that makes the patched source from the checked crates.io archives |
| [`docs/VISION.md`](docs/VISION.md) | The vision, the plan of record |
| [`docs/appearance/`](docs/appearance/README.md) | Appearance design, theme specification and implementation plan |
| [`docs/research/`](docs/research/) | Prior-art research and compositor records |
| [`docs/branding/`](docs/branding/) | The approved brand kit and the rounds that led to it |
| [`docs/development/`](docs/development/) | Current Void build and run guidance, and dated validation records |
| [`docs/archive/`](docs/archive/) | The Fedora blueprint and the substrate vision. Not current. Do not build on them |
| [`DESIGN.md`](DESIGN.md), [`PRODUCT.md`](PRODUCT.md), [`docs/design-craft.md`](docs/design-craft.md), [`.impeccable/`](.impeccable/) | The design system, the product brief, the UI craft defaults, and the design review evidence |

## Build and test

For UI/UX work, the [desktop feature map](lab/void/README.md#check-a-desktop-change)
pairs each interaction with a command and the captures to inspect.
To [measure launch performance](lab/void/README.md#measure-launch-performance),
run `lab/void/launch_timing.py --only editor` with the app you are changing.
For [typing, Preview clicks and scrolling](lab/void/README.md#measure-interaction-performance)
in Editor, run `lab/void/interaction_timing.py`.

```sh
python3 -m unittest discover -s base -p "test_*.py"
python3 -m unittest discover -s lab/void -p "test_*.py"
python3 -m unittest discover -s .github/workflows -p "test_*.py"   # which jobs CI runs for a change
base/void_base.py check        # build Base with the desktop, boot it, and check it
lab/void/compositor_check.py   # the compositor, on a copy of Base's image booted under UEFI
lab/void/desktop_check.py      # the desktop and Base boot checks, on a copy of Base's image booted under UEFI
```

The compositor's own build and test commands are in its
[README](compositor/README.md#build-and-test). All other Rust crates (apps,
libraries, Base services, and Lever) share the root Cargo workspace
(`Cargo.toml`, `Cargo.lock`, and `target/`). See [`apps/`](apps/README.md) for
how to build and run the GPUI apps.

## Working in this repository

- [`AGENTS.md`](AGENTS.md) is the standard for how we and our agents work:
  pull requests, merging, and checks.
- Use the terms in the [glossary](GLOSSARY.md). When a term is missing or wrong,
  change the glossary first.
- A decision that is hard to reverse amends the [vision](docs/VISION.md) or the
  [architecture guide](docs/architecture.md).
- [`docs/archive/`](docs/archive/) is history. Where it disagrees with the
  vision, the vision is right.
- CrowbarOS is [MIT](LICENSE). Third-party parts keep their own terms: the GPUI
  patches and the adapted GPUI text input in `apps/shell` and
  `libs/crowbar-ui` are Apache-2.0, and the bundled fonts are OFL-1.1.
