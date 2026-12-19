# Interface development on Void

Use the [Void development guide](local-vms.md) for current build/run commands
and the [desktop check](../../lab/void/README.md#the-desktop-check).
The [Fedora workflow](../archive/fedora-workflow/README.md) is archived.

| Page | Purpose |
| --- | --- |
| [local-vms.md](local-vms.md) | Current Void environments, direct Cargo builds, and remaining integration tasks |
| [formal-verification.md](formal-verification.md) | Formal verification with Kani: standards, local runner, counterexamples, test rationalization, and CI integration |
| [gpu-vulkan.md](gpu-vulkan.md) | Graphics evidence and boundaries for Void qualification |
| [Spelling plan](spelling-plan.md) | Offline spelling in the drawer, Editor and screenshot labels, with shared settings, delivery issues and acceptance checks |
| [Projects in Lever](lever-projects.md) | Starting and finding threads in a project, Side, copies and [delivery checks](lever-project-issues.md) |
| [Capabilities in Lever](lever-capabilities.md) | Specialized Providers, harness-backed image generation, MCP/app seam and [delivery checks](lever-capabilities-issues.md) |
| [Lever plan](lever-plan.md) | Eight goals, design decisions, current behavior and [remaining issues and acceptance checks](lever-issues.md) |
| [Delegation in Lever](lever-delegation.md) | The first 16 deliveries, from turn ownership to one local assignment and a council of independent reviewers |
| [Running the council](lever-council-2026-12-13.md) | Installed harnesses, scripted providers, three independent reviews, one stopped reviewer and the limits of the trials |
| [Checking review harnesses](lever-review-harnesses-2026-12-12.md) | Main sessions, helper calls, access, Model and effort checks, refusals and Stop across the five adapters |
| [Antigravity through Lever](antigravity-authenticated-2026-12-12.md) | CLI sign-in, session folders, permission requests, MCP and Stop following the [ACP checks](antigravity-acp-2026-12-11.md) |
| [Installing Antigravity](antigravity-install-2026-12-12.md) | Lever Settings, the official CLI download, restart, existing programs and install conflicts |
| [Antigravity sign-in recovery](antigravity-sign-in-2026-12-12.md) | Per-instance login guidance and retrying a failed turn after the CLI regains access to a sign-in |
| [Antigravity questions](antigravity-questions-2026-12-12.md) | Single and multiple choices, custom answers, Skip and Stop through the official CLI |
| [Steering Antigravity](antigravity-steering-2026-12-12.md) | Follow-ups during a running command, Stop and uncertain delivery |
| [Antigravity terminal sessions](antigravity-discovery-2026-12-12.md) | Discovering, loading and continuing terminal conversations across projects and settings folders |
| [Antigravity workers](antigravity-workers-2026-12-12.md) | Native subagent and Swarm launches, replay, background commands and cancellation |
| [Antigravity worker requests and reports](antigravity-worker-rows-2026-12-12.md) | Matching commands, questions and replies to live subagents and stopping a whole Swarm turn |
| [A returning Swarm worker](antigravity-returning-worker-2026-12-12.md) | A command request from the same worker on a later turn |
| [Void desktop acceptance](void-desktop-smoke-2026-11-15.md) | 37 passing checks for the desktop and Settings, as they were on that date |
| [Desktop services record](desktop-services-validation-2026-11-29.md) | An Electron desktop app from a vendor on Base, with each earlier failure now passing: the session bus, the keyring, notifications, the portal's appearance, and an attached picker |
| [Vendor apps on Base](vendor-apps-on-base-2026-11-30.md) | The three shipped recipes, Codex, Claude Code, and T3 Code, installed, started, listed, and removed in the graphical guest with `crowbar-install`, the command `crowbar vendor-apps` has since replaced; a second run shows Codex starting once its recipe takes Codex's package |
| [Google Chrome on Base](google-chrome-on-base-2026-11-30.md) | Google Chrome installed from Google's apt repository with `crowbar-install`, the command `crowbar vendor-apps` has since replaced, in the launcher with its icon, started with its user-namespace sandbox, listed, and checked for updates, on real hardware |
| [Google Chrome and the desktop's appearance](google-chrome-appearance-2026-12-18.md) | Google Chrome following the desktop's dark and light through the portal, live, for its window and web content; Chrome's own themes and modes, a theme extension, and what high contrast reaches, on real hardware; motion and accent are not served yet |
| [Fedora retirement acceptance](fedora-retirement-completion-2026-11-15.md) | Post-retirement desktop/Base checks and preservation audit |
| [Fedora retirement preparation](fedora-retirement-2026-11-15.md) | Earlier archive preservation and build checks, recorded before desktop acceptance |
| [Radeon 610M record](../research/fulcrum-radeon-610m-2026-11-20.md) | The same machine with its integrated Radeon, on Mesa: the desktop flow, the GPU, the cursor plane, the monitor, and suspend |
| [RTX 5060 record](../research/fulcrum-rtx-5060-2026-11-20.md) | Base's image and Fulcrum on real hardware with NVIDIA's driver: the desktop flow, the GPU, the cursor plane, the monitor, and suspend |
| [NVIDIA suspend record](../research/nvidia-suspend-2026-11-21.md) | Base's image keeping NVIDIA's video memory across suspend, on the RTX 5060 machine |
| [Still desktop on the RTX 5060](../research/rtx-5060-still-desktop-2026-11-21.md) | A still desktop, locked and unlocked, drawing one frame a minute on the RTX 5060 machine |
| [Radeon 610M, after the fixes](../research/radeon-610m-rerun-2026-11-21.md) | The integrated Radeon again on `main` with the fixes: a still desktop, which GPU each app draws on, the monitor unplugged, and locked across suspend |
| [Lever's footprint](../research/lever-footprint-2026-11-25.md) | Lever's idle memory (4.27 MiB) and start-to-answer time (9 ms warm, 20 ms cold) under runit in the VM, against 50 MiB and 1 second |
| [The Harness's footprint](../research/harness-footprint-2026-11-22.md) | Historical record of the retired Pi Durable Harness's idle memory and start time under runit in the VM, against the limits set for it then |
| [NVIDIA/DRM record](../research/compositor-nvidia-2026-11-15.md) | GPUI and compositor on Void hardware, resize, and suspend/resume |
| [shell validation](shell-validation-2026-11-14.md) | Historical shell behavior checks and captures |
| [Settings validation](studio-settings-validation-2026-11-14.md) | Historical persistence, input, and visual checks |
| [GPUI validation](gpui-validation-2026-11-14.md) | Historical toolkit rendering/input evidence |
| [GPU validation](gpu-validation-2026-11-14.md) | Historical Intel VirtIO results |
| [VM validation](vm-validation-2026-11-14.md) | Historical Fedora VM results |

Dated validation pages and their assets stay unchanged. Historical commands in
them are evidence, not supported setup instructions. The archive manifest maps
retired script/recipe paths to their copies. Current Base work uses the
[Void lab](../../lab/void/README.md).
