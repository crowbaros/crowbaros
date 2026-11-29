# The Agent at hand against a real Model

**Result (November 28, 2026): on real hardware (signed in to OpenAI via OAuth,
running `openai/gpt-6.2-astra`) and in the QEMU VM (using OpenCode's free hosted
Models, running `opencode/big-pickle`), Base built from `main` at `a91e9cf2`
plus the fixes from this branch completed all ten Milestone 3 flows end to end:
first summon and choice, provider sign-in, Ask first command request, Full
access, a second thread, a subagent, mid-turn steering (and queued-message
fallback), a session started by hand, making a thread a project, and a
`SIGKILL` of `crowbar-lever` mid-turn. Five bugs surfaced during live hardware
testing; all five are tracked in
[issue 445](https://github.com/crowbaros/crowbaros/issues/445), fixed on this
branch, and re-verified live on both real hardware and the VM.**

This is the dated record [issue 385](https://github.com/crowbaros/crowbaros/issues/385)
asks for (parent [issue 371](https://github.com/crowbaros/crowbaros/issues/371)).
Jim Martin signed in with his own OpenAI account on real hardware; a coding
agent built Base, wrote it to the test machine's USB SSD, drove the live
hardware desktop over KVM and SSH, fixed the issues found, re-verified them on
real hardware, and ran the full ten-step flow again in the QEMU VM with the lab
account (`crowbar`). Clean VM captures are in
[`evidence/agent-at-hand-real-model-2026-11-28/`](evidence/agent-at-hand-real-model-2026-11-28/).

## Systems and versions

| | Real hardware | QEMU VM |
| --- | --- | --- |
| Machine | Ryzen 5 7500X3D, 16 GB, UEFI, booted from a USB SSD; GeForce RTX 5060 on `HDMI-A-2` (`3840x2160` at 30 Hz, `3.0x` scale) | QEMU with KVM (`Virtual-1`, `1280x960`) |
| Base commit | `main` at `a91e9cf2`, with branch fixes `868d9742`, `99508f29`, `f87e52b2` deployed and re-verified live | Rebuilt Base image from the same branch commits (`--lab-account`) |
| Kernel | `6.18.65_1` | `6.18.65_1` |
| Bundled harness | OpenCode `v2.4.1` | OpenCode `v2.4.1` |
| Lever | `crowbar-lever 0.1.0` | `crowbar-lever 0.1.0` |
| Model | `openai/gpt-6.2-astra` (OpenAI OAuth, 20 Models loaded) | `opencode/big-pickle` (OpenCode free hosted Models, 11 Models loaded) |

## Ten Milestone 3 flows

| # | Flow | Real hardware (`openai/gpt-6.2-astra`) | QEMU VM (`opencode/big-pickle`) |
| --- | --- | --- | --- |
| 1 | **First summon and its choice** | `Super+Space` opened the Agent's surface with `harness_started: false` and `models_chosen: false`, showing `Use free hosted Models`, `Sign in to a provider`, and `Already signed in? Check Models`. Caught focus-contrast bug on the primary button ([#445](https://github.com/crowbaros/crowbaros/issues/445)); fixed and re-verified. | `Super+Space` opened the same first-run view (`harness_started: false`). Focusing `Use free hosted Models` kept crisp contrast (`vm-01b-first-summon-primary-focus.png`). Choosing it kept OpenCode unstarted until `/model ` opened and loaded 11 free Models (`opencode/big-pickle` default). |
| 2 | **Sign-in** | Pressing `Sign in` opened `foot` (`com.crowbaros.AgentSignIn`) running `crowbar-agent login` / `opencode auth login`. After Jim signed in via OAuth in Chromium, Lever loaded 20 OpenAI Models live with no Lever or shell restart. Caught keyboard-focus loss after closing sign-in ([#445](https://github.com/crowbaros/crowbaros/issues/445)); fixed and re-verified. | Pressing `Sign in` opened `Agent Sign In` running `opencode auth login` (`vm-02-sign-in-terminal.png`) and displayed *"Sign-in opened in a terminal. New Models will appear here as soon as it ends."* After closing the terminal without credentials, the run proceeded with `Use free hosted Models`. |
| 3 | **Thread running a command after a request** | In `Ask first`, `uname -r && id -un` paused with `Request · Run a command` (`Allow once Alt+1`, `Always allow Alt+2`, `Reject Alt+3`). Putting the surface away moved the bar mark to `waiting`. `Alt+1` ran the command and returned `6.18.65_1` and the person's account name. | In `Ask first`, `uname -r; id -un` paused with `Request · Run a command` (`vm-03-ask-first-request.png`), moved the bar mark to `waiting` when hidden, and after `Alt+1` returned `6.18.65_1` and `crowbar`. |
| 4 | **Full access** | Switched the thread to `Full access` via `/mode ` and ran `echo FULL_ACCESS_OK && date -u`: completed with 0 requests. Also verified `/model ` (20 OpenAI Models) and `/effort ` (`Low`, `Medium`, `High`, `Xhigh`, `Max`, `Default`). | Switched the thread to `Full access` via `/mode ` and ran `echo VM_FULL_ACCESS_OK`: completed with 0 requests and returned `VM_FULL_ACCESS_OK`. |
| 5 | **Second thread** | Opened a new thread (`Ctrl+L`, `Ctrl+N`). Started in `Ask first` while Thread 1 stayed in `Full access`; returned `"Paris is the capital of France."`. | Opened a new thread (`Ctrl+L`, `Ctrl+N`, `threads_count: 2`). Started in `Ask first` while Thread 1 stayed in `Full access`; returned `"Tokyo"`. |
| 6 | **Subagent** | Initial pass caught OpenCode v2.4.1's built-in `general`/`explore` subagents bypassing `Ask first` ([#445](https://github.com/crowbaros/crowbaros/issues/445)). After the fix, the subagent paused with `Subagent · Identify Linux distribution · Run a command` (`cat /etc/os-release`); `Alt+1` allowed it, and the harness's follow-up turn (`from_harness: true`) reported `Void Linux`. | In `Ask first`, the subagent (`Check OS distribution`) paused with `Subagent · Check OS distribution · Run a command` on `cat /etc/os-release` (`vm-04-subagent-request.png`). `Alt+1` allowed it, and the harness follow-up turn (`from_harness: true`) reported `Void Linux`. |
| 7 | **Message steered into a turn** | Sent `"Also include the exact word STEER_LIVE_OK in your final reply."` while `sleep 10 && echo STEP_ONE_DONE` ran in `Full access`. Lever steered it directly into Turn 1 (`turns_count: 1`, `steered` populated); the reply included both `STEP_ONE_DONE` and `STEER_LIVE_OK`. | Typed a follow-up over QMP while `sleep 10; echo VM_STEP1` ran. Because QMP keystroke delivery finished just as the command completed, OpenCode declined mid-turn steering (`promptRequired`) and Lever queued it cleanly as Turn 2 (`turns_count: 2`). |
| 8 | **Session started by hand** | Ran `opencode run --model openai/gpt-6.2-astra` in `/tmp/hand-live-test`. Lever discovered it in ~1 s, grouped it under `/tmp/hand-live-test`, imported Turn 1 and its act on open, and a follow-up from the surface continued the same session (`HAND_LIVE_OK`). | Ran `opencode run --model opencode/big-pickle` in `/tmp/vm-hand-test`. Lever discovered the session, imported it on open (`imported_turns: 2`), and a follow-up from the surface continued it and returned `VM_HAND_OK`. |
| 9 | **Thread made a project** | Both paths tested: `/project` created `~/Projects/live-drawer-proj` (Turn 2 ran `pwd` there and recalled `COBALT_FALCON_42`); Model-invoked `make_project` created `~/Projects/live-tool-proj` and caught empty detail on OpenCode's code-mode `execute` request card ([#445](https://github.com/crowbaros/crowbaros/issues/445)). After the fix (`live-tool-proj-v2`), the card showed `return await tools.crowbar.make_project({name:"live-tool-proj-v2",place:"~/Projects"})`. | `/project` in the Agent's surface created `/home/crowbar/Projects/vm-proj`; Turn 2 verified `pwd` in that folder and recalled Turn 1's phrase (`VM_PROJ_77`). |
| 10 | **Kill of `crowbar-lever` mid-turn** | Sent `SIGKILL` to Lever's supervised PID (`828`) while `sleep 25` ran. OpenCode, the MCP bridges, and `sleep 25` all died with Lever; runit restarted Lever (`4949`); the shell reconnected automatically; Turn 3 marked `interrupted`; Turn 4 reloaded the original session with zero warnings and recalled `AMBER_OWL_99`. | Sent `SIGKILL` to Lever (`639`) while `sleep 25` ran. `sleep 25` exited with Lever (`leftover_sleep: ""`); runit restarted Lever (`2254`); the shell reconnected and showed `Interrupted.` (`vm-05-after-lever-kill.png`); Turn 3 recalled `VM_KILL_88` with zero notes (`threads_count: 7`). |

## What went wrong and how it was fixed

All five issues discovered during live testing are logged in
[issue 445](https://github.com/crowbaros/crowbaros/issues/445) and fixed on this
branch:

1. **Primary drawer button lost contrast when keyboard-focused (`apps/shell`, `868d9742`).**
   Tabbing onto `Use free hosted Models` on the first-run view (or `Make project`
   in the `/project` form) overrode the accent background with the dark surface
   color while keeping dark text, making the label nearly unreadable. Fixed by
   preserving the accent fill on primary buttons across focus and hover states
   with a crisp focus ring.
2. **Closing the sign-in terminal left Wayland keyboard focus unset while the composer still painted an active caret (`apps/shell`, `868d9742`).**
   Clicking `Sign in` intentionally released Agent keyboard focus so the sign-in
   terminal could receive input, but finishing sign-in did not ask Fulcrum to
   return keyboard focus to the Agent's surface, and the composer painted a
   blinking caret even when the surface was unfocused. Fixed by requesting Agent
   keyboard focus on leaving the first-run choice and gating caret drawing on
   `window.is_window_active()`.
3. **OpenCode v2.4.1 subagents bypassed `Ask first` (`lever`, `99508f29`).**
   OpenCode's built-in `general` and `explore` subagents define their own
   allow-all / allow-shell permission rules and do not inherit primary-agent
   rules, so a subagent spawned from an `Ask first` thread ran `cat /etc/os-release`
   with no request. Fixed by defining `crowbar-ask-first-general` and
   `crowbar-ask-first-explore` subagents in Lever's OpenCode config with
   `Ask first` rules, denying built-in `general`/`explore` on `crowbar-ask-first`,
   and denying `crowbar-ask-first-*` on `build` and `plan`.
4. **OpenCode v2.4.1 code-mode `execute` requests showed empty detail (`lever`, `99508f29`).**
   When a real Model invoked `crowbar.make_project` through OpenCode's code-mode
   `execute` tool (`rawInput: {"code": "..."}`), the request card displayed only
   `execute` with an empty detail line. Fixed by extracting `rawInput.code` in
   `request_detail` and `value_to_detail` so the person sees the exact code
   snippet before answering.
5. **Host `TMPDIR` broke `base/void_base.py build` inside chroot (`base`, `f87e52b2`).**
   When the host environment exported a `TMPDIR` that did not exist inside the
   Base chroot, `chroot "$R" grub-mkstandalone` failed with `cannot make temporary directory`.
   Fixed by running `unset TMPDIR` in `base/host/image.sh`.

## Other checks and observations

- **Desktop context:** On real hardware, with `foot` open beside the Agent's
  surface, the Model reported the active `foot` window from Fulcrum's desktop
  context, and unfocusing the surface hid the composer caret after Fix #2.
- **Sockets and state modes (real hardware):** `/run/crowbar-lever` (`2750`),
  `/run/crowbar-lever/surface` (`0660`), `/run/crowbar-trusted/agent/compositor`
  (`0660`), person socket directory (`0700`) and socket (`0600`), and Lever's
  state files (`0600` inside `0700`) all matched the expected permissions.
- **Lever memory footprint (real hardware, after 11 threads):** `Rss: 8096 kB`,
  `Pss: 4227 kB`, `Private_Dirty: 764 kB`.
- **Minor non-blocking observations:**
  - `foot` prints `warning: foot: invalid locale, falling back to 'C.UTF-8'` on
    Base (visible in the VM captures below).
  - Before `Choose folder...` is clicked in `/project`, the place suggestions
    briefly include both `~/Projects` and `/home/<person>/Projects` until
    `list-dirs` returns the person's home path.
  - `crowbar-lever mcp-bridge` helper processes share the `crowbar-lever`
    process name (`comm`), so targeting Lever itself for `SIGKILL` uses runit's
    `/var/service/crowbar-lever/supervise/pid`.

## Captures (QEMU VM on the same branch)

All captures below come from the QEMU VM run using the public lab account
(`crowbar`) against `opencode/big-pickle`:

| First summon (`Use free hosted Models` focused, Fix #1) | Provider sign-in terminal (`Agent Sign In`) |
| --- | --- |
| ![First summon with primary button focused](evidence/agent-at-hand-real-model-2026-11-28/vm-01b-first-summon-primary-focus.png) | ![Sign-in terminal running opencode auth login](evidence/agent-at-hand-real-model-2026-11-28/vm-02-sign-in-terminal.png) |

| `Ask first` command request (`uname -r; id -un`) | Subagent `Ask first` request (`cat /etc/os-release`, Fix #3) |
| --- | --- |
| ![Ask first request for uname and id](evidence/agent-at-hand-real-model-2026-11-28/vm-03-ask-first-request.png) | ![Subagent Ask first request for cat /etc/os-release](evidence/agent-at-hand-real-model-2026-11-28/vm-04-subagent-request.png) |

| After `SIGKILL` of `crowbar-lever` mid-turn (`Interrupted.` and composer ready) |
| --- |
| ![After killing crowbar-lever mid-turn](evidence/agent-at-hand-real-model-2026-11-28/vm-05-after-lever-kill.png) |
