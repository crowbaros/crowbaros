# Picking up the work

Where the buildout paused, how to run everything, what trips people up, and how to start each next piece. [The plan](PLAN.md) has where each milestone stands. This page is how to get moving again. Keep it current when the work pauses.

Super+Shift+T, Super+Shift+B and Super+Shift+A ask the shell to open
themes, wallpapers and Appearance on the [control channel](../README.md).
They are inactive while locked or during a protected ask. Super+W keeps
its close gesture with or without Shift.

The shell asks for [frame capabilities](../tests/fixtures/shell-control/README.md#window-frames)
and applies the colors, border, top corners and shadow through
`set_frame_style`. The color-only `set_theme` selects a square frame.
The background sets the tone of the titlebar, controls and built-in icons.
A protected ask gets only the tone at first activation. Its system
palette stays with it through redraws and a return to the queue.
Input geometry and lock colors remain fixed. Super+Ctrl+Shift+R restores
Fulcrum's default frame and colors immediately and asks the shell to recover
[the saved appearance](../../docs/appearance/architecture.md#apply-preview-and-recovery).

The shell also owns a bounded, volatile clipboard history through its
control connection.
Super+V and Super+. open its history and character overlays. Lock clears
history and cancels pending capture; the Agent channel has no history API.

## Where it paused

Fulcrum runs CrowbarOS's desktop on Base's image. The shell and the person's apps each have a socket that takes one user ID. Copy and paste, the primary selection, and drag and drop work between the shell and every app, and a new window takes the keyboard, as on any desktop. The desktop starts locked, the person's password unlocks it through Base's helper, and a compositor restart comes back locked. CrowbarOS's desktop check shows each of these on a copy of Base's image, booted under UEFI.

The [Fjord screensaver](../../base/launcher/README.md#idle-art) uses a
separate connection for each timed or manual visit. Try **Start Screensaver**
in the launcher and **Wake on mouse** in Studio Settings under Power. Run `cargo test --locked --test suite idle_art`
in `compositor/` and `cargo test --locked -p crowbar-launcher idle::` at
the repository root. Both sides read the [invitation fixture](../tests/fixtures/idle-art/README.md).
The tests need no installed player. A physical display sleep and return
with the installed pair still needs a hardware run.

- **Built:** Milestones 1 to 6, 8, and 9, and Milestone 7 but for input devices' settings. Milestones 3, 7, and 8 have run on the test machine's RTX 5060 and its integrated Radeon, with one monitor ([the records](../../docs/development/README.md)).
- **Waiting on a decision:** input devices' settings. Of what Fulcrum offers the Agent, the summon gesture is built: Super+Space, and the keyboard's way to the Agent's surface and back.
- **Waiting on hardware:** the run on Jason Alexander's Mesa machine ([crowbaros#228](https://github.com/crowbaros/crowbaros/issues/228)), and on either machine the rows no record has yet: a second monitor, with mixed scale and locked across suspend, and a dense panel's scale.

The shell and ordinary apps can take an output or region screenshot with
`grim` through wlr-screencopy version 1. To exercise the external client
against a private headless Fulcrum, run the following from `compositor/`
with `grim` installed.

```sh
cargo test --locked --test suite grim_captures -- --ignored
```

The Void compositor check saves `grim-output.png` and `grim-region.png` beside
its log, compares the region with the same pixels of the output, and checks
that both captures fail while the desktop is locked.

## Next, without a new record

### The hardware runs

Base's image boots a real machine from a USB disk, and the desktop runs there as it does in the VM. The test machine has its runs and records, each with one monitor. What is missing is a run on the Mesa machine, and the rows that need a second monitor or a dense panel, each with a dated record.

1. Build the image with your own account file, write it to a disk, and boot the machine, as [Base on a real machine](../../base/HARDWARE.md) says.
2. Run each row of [Running Fulcrum on real hardware](hardware-runs.md), and read the compositor's log over SSH.
3. Write the dated record the guide asks for, with the log beside it. A row that fails opens an issue.

## Running everything

- **Fulcrum's own checks:** the commands under the README's [Build and test](../README.md#build-and-test). CI runs the same. The GL tests draw with llvmpipe in CI. Run them locally with `LIBGL_ALWAYS_SOFTWARE=1` as well as on your GPU.
- **CrowbarOS's guest checks,** from the repository's root, one at a time (both share `.lab/base/` with Base's build):
  - `lab/void/compositor_check.py` builds Base's image, boots a copy under UEFI, and checks what the compositor serves.
  - `lab/void/desktop_check.py` builds Base's image and runs Base's boot checks and the whole desktop on a copy of it, booted under UEFI.
  - Evidence (logs, screenshots, `results.json`) lands under `.lab/`. Attach the log to the pull request.
- **The desktop starts locked.** Press Enter if the sign-in card is hidden. Type the person's password and press Enter. The checks build the lab account, `crowbar`, whose password is `crowbar`.

## Getting a change into Base

1. A change reaches Base when its pull request merges. Run the guest check, and the desktop check if the desktop changes, and attach the evidence.
2. When the shell, the image, or the lab needs its own half of the change, it goes in the same pull request.
3. A new global is offered to every client unless `src/policy.rs` refuses it to one. Refusing one takes an entry in `APPS_REFUSED` or `SHELL_REFUSED`, a test of who is refused it, and the matching list in `lab/void/compositor_check.py`, which reads `APPS_REFUSED`. A global the compositor makes for every client also goes in the lists of `tests/suite/table.rs` and `lab/void/compositor_check.py`.

## Things that trip people up

- **The shell's messages span the compositor, the shell, and Base:**
  - in `compositor/`, the shell's messages are in `src/control.rs`, lock and the unlock authority in `src/lock.rs`, and the layout of displays in `src/layout.rs` and `src/output.rs`;
  - the shell's half is in `apps/shell/src/session.rs` and `main.rs` (`LockScreen`);
  - Base's half is the unlock helper, `base/helpers/src/unlock.rs`, and in `base/desktop/`: `unlock-run`, `zzz-lock`, `compositor-run`, and `shell-run`, with the account set up in `base/host/image.sh`.
- **The shell is not rustfmt-clean.** `cargo fmt` in `apps/shell` reformats files a change does not touch, so do not run it there. Its CI runs `cargo test` only.
- **Virtual GPUs hide the cursor plane** unless the compositor sets `DRM_CLIENT_CAP_CURSOR_PLANE_HOTSPOT` and fills in the hotspot. Fulcrum does both; keep them.
- **The unlock helper reads `/etc/shadow` through libcrypt** (libxcrypt's `crypt_rn`), linked from Base's helpers, `base/helpers/src/crypt.rs`. Base's image has no Python.
- **Squash merges** leave local branches that `git branch --merged` does not count as merged. Delete them by name once their pull request is merged.
