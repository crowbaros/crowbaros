# Fulcrum

Fulcrum is the CrowbarOS Wayland compositor, in `compositor/`. The
[repository's standard](../AGENTS.md) holds here: its branches, pull requests,
and checks. This file adds what holds only for the compositor.

## Ground rules

- [The plan](docs/PLAN.md) orders the work. The [README](README.md) says what is
  built and where it lives. [Picking up the work](docs/picking-up.md) says where
  the work paused and how to start the next piece; keep it current when the
  work pauses.
- CrowbarOS decides what the compositor must do: who its clients are, what each
  is offered, what it draws, and how a person confirms. A change to any of those
  amends the [vision](../docs/VISION.md) or the
  [architecture guide](../docs/architecture.md), in the same pull request as
  the code or before it.
- Write with the terms in the [glossary](../GLOSSARY.md).
- What Fulcrum draws, such as titlebars, Fjord and the ask card, follows the
  [design system](../DESIGN.md) and the
  [craft guide](../docs/design-craft.md).
- Dated records in [`docs/`](docs/) stay as written. New results get a new
  record.
- Keep the binary named `crowbar-compositor` until CrowbarOS's services change
  in a pull request of their own.

## Dependencies

These hold for every change ([the plan](docs/PLAN.md)):

- **No crate from the Smithay organization**: not `smithay`, the `wayland-rs`
  crates, `drm`, `gbm`, `input`, `calloop`, or `libseat`. A test fails if one
  appears in `Cargo.lock`.
- **The only C libraries are Mesa's EGL, GLES, and GBM, libinput, and
  libxkbcommon.** Adding another amends the
  [architecture guide](../docs/architecture.md).
- **`unsafe` code lives in `sys/` alone.** Every other crate forbids it.
- **Study Smithay for design ideas and write the implementation here.** Otto
  is MIT and its code may be adapted with attribution. Use niri, COSMIC,
  Pinnacle, and Jay as design references.
- A new crate of any kind needs a reason in the pull request that adds it.

## Pull requests

- The title's scope is `compositor`, as for every compositor change in this
  repository.
- One pull request does one thing. A change that needs the shell, the lab, or
  Base too changes them in the same pull request.

## Checks

| Run | When |
| --- | --- |
| The commands under the README's [Build and test](README.md#build-and-test) | Every change to code. CI runs them too |
| `cargo run -p fulcrum-codegen` | A change to `protocols/`. Commit what it writes |
| `lab/void/compositor_check.py`, from the repository's root | When the person you work for asks; no pull request waits on it. Attach the evidence log it writes |

A bug fix comes with a test that fails without the fix. Every client is
offered a new protocol global unless `src/policy.rs` refuses it. Refusing one
to a client takes an entry in that client's list there, a test of who is
refused it, and the matching list in `lab/void/compositor_check.py`.

## Reaching Base

A compositor change reaches Base when its pull request merges. Pull requests
from before Fulcrum's code lived in this repository are in the archived
`crowbaros/fulcrum` repository.
