# Interface development on Void

Use the [Void development guide](local-vms.md) for current build/run commands
and the [desktop check](../../lab/void/README.md#the-desktop-check).

| Page | Purpose |
| --- | --- |
| [local-vms.md](local-vms.md) | Current Void environments, direct Cargo builds, and remaining integration tasks |
| [Room for builds and a guest](build-capacity-2026-12-27.md) | Elapsed time, peak memory, stalls and a guest's wait beside two or three builds |
| [Reusing builds between checkouts](build-reuse-2026-12-29.md) | A compiler cache and a copied build against a plain second build of Lever, and what releasing one checkout's outputs gives back |
| [What CI compiles for Lever's tests](lever-build-reuse-2026-12-29.md) | How much of Lever's CI time is repeated building, why the jobs keep their own builds, and the smaller daily harness build |
| [Setting up the Interface jobs](interface-setup-2026-12-29.md) | The packages each Interface leg needs, what its build archive costs, what a protocol edit builds again, and why the archive stays as it is |
| [formal-verification.md](formal-verification.md) | Formal verification with Kani: standards, local runner, counterexamples, test rationalization, and CI integration |
| [Spelling plan](spelling-plan.md) | Offline spelling in the drawer, Editor and screenshot labels, with shared settings, delivery issues and acceptance checks |
| [The Software app's design](software-app.md) | Approved mockups for finding, installing and updating apps in one place, in Dark, Light and a narrow window, with the rules behind each screen |
| [Projects in Lever](lever-projects.md) | Starting and finding threads in a project, Side, copies and [delivery checks](lever-project-issues.md) |
| [Project walkthrough](lever-project-walkthrough-2026-12-30.md) | Starting from a folded project, returning to drafts and requests, following direct links, reviewing the list in both themes and verifying edits from two copies |
| [Local project workflow acceptance](lever-project-workflow.md) | How to run the seven requests for #1046 and [what the scripted comparison showed](lever-project-workflow-2026-12-30.md) |
| [Capabilities in Lever](lever-capabilities.md) | Specialized Providers, harness-backed image generation, MCP/app seam and [delivery checks](lever-capabilities-issues.md) |
| [Remote access](remote-access.md) | Phone control for Lever over Tailscale, `crowbar-remote`, P-256 DPoP pairing, `crowbar-mobile` and [delivery checks](remote-access-issues.md) |
| [Lever plan](lever-plan.md) | Eight goals, design decisions, current behavior and [remaining issues and acceptance checks](lever-issues.md) |
| [Delegation in Lever](lever-delegation.md) | The first 16 deliveries, from turn ownership to one local assignment and a council of independent reviewers |
| [Running the council](lever-council-2026-12-13.md) | Installed harnesses, scripted providers, three independent reviews, one stopped reviewer and the limits of the trials |
| [One kind of delegate](lever-one-delegate-2026-12-24.md) | A live Antigravity parent with Full access, what its delegates could do, the faults the run found in new folders, and the offline runs on Codex, OpenCode and Claude Code |
| [Delegates that delegate](lever-nested-delegates-2026-12-25.md) | Three levels of Full access and a delegate that only reads on the real Codex, OpenCode and Claude Code, offline with scripted Models, and what each level was offered |
| [Delegates in their own copies](lever-delegate-copies-2026-12-26.md) | The card's answer by keyboard, rows, a refused copy and Stop in a guest, one request to the real Codex, Claude Code and OpenCode, and the open files and memory of four copies at once |
| [Live councils in copies](lever-council-in-copies-2026-12-26.md) | Councils with a Codex and an Antigravity parent on real Models, each reviewer in its own copy with Full access, and a repair brought back from a copy |
| [Results while the parent works](lever-result-notices-2026-12-24.md) | Codex and Claude Code as the parent of three tasks: a notice in the working turn, results already read, and waking for each result or the whole group |
| [Fast modes and Ultracode](lever-switches-2026-12-23.md) | Codex Fast, Claude Code fast mode and Ultracode through Lever on the installed programs with scripted Models and two signed-in turns, what each needs, and what stays open |
| [Checking review harnesses](lever-review-harnesses-2026-12-12.md) | Main sessions, helper calls, access, Model and effort checks, refusals and Stop across the five adapters |
| [Antigravity through Lever](antigravity-authenticated-2026-12-12.md) | CLI sign-in, session folders, permission requests, MCP and Stop following the [ACP checks](antigravity-acp-2026-12-11.md) |
| [Antigravity Full access](antigravity-full-access-2026-12-23.md) | What a tool request says, the reported modes, the terminal sandbox and Full access through Lever |
| [Installing Antigravity](antigravity-install-2026-12-12.md) | Lever Settings, the official CLI download, restart, existing programs and install conflicts |
| [Messages without an answer](lever-unanswered-turns-2026-12-23.md) | What Codex, Claude Code, OpenCode and Antigravity report with no network, a lost connection, no sign-in and a limit, and what Lever makes of it |
| [Reading a draft before answering Claude Code](lever-claude-drafts-2026-12-26.md) | Two hosted Models through Lever, the terminal while the question waited and a replay in the Agent drawer |
| [Reading a draft after a command](lever-claude-drafts-2026-12-30.md) | A missing invitation with Claude Code and Opus 5.6, and the full invitation in a waiting question |
| [A follow-up while a command runs](lever-claude-follow-ups-2026-12-24.md) | How long Claude Code, Codex and OpenCode hold a message during a command, what `send_now` and `background_tasks` do, and both through Lever |
| [Antigravity sign-in recovery](antigravity-sign-in-2026-12-12.md) | Per-instance login guidance and retrying a failed turn after the CLI regains access to a sign-in |
| [Antigravity sign-in status](antigravity-sign-in-status-2026-12-23.md) | What `agy login --status` answers when signed in, without a keyring and for separate folders |
| [Antigravity questions](antigravity-questions-2026-12-12.md) | Single and multiple choices, custom answers, Skip and Stop through the official CLI |
| [Steering Antigravity](antigravity-steering-2026-12-12.md) | Follow-ups during a running command, Stop and uncertain delivery |
| [Antigravity terminal sessions](antigravity-discovery-2026-12-12.md) | Discovering, loading and continuing terminal conversations across projects and settings folders |
| [Antigravity workers](antigravity-workers-2026-12-12.md) | Native subagent and Swarm launches, replay, background commands and cancellation |
| [Antigravity worker requests and reports](antigravity-worker-rows-2026-12-12.md) | Matching commands, questions and replies to live subagents and stopping a whole Swarm turn |
| [A returning Swarm worker](antigravity-returning-worker-2026-12-12.md) | A command request from the same worker on a later turn |
| [Void desktop acceptance](void-desktop-smoke-2026-11-15.md) | 37 passing checks for the desktop and Settings, as they were on that date |
| [Desktop services record](desktop-services-validation-2026-11-29.md) | An Electron desktop app from a vendor on Base, with each earlier failure now passing: the session bus, the keyring, notifications, the portal's appearance, and an attached picker |
| [Seven vendor apps for the catalog](catalog-vendor-apps-2026-12-25.md) | Brave, Edge, Zen, Obsidian, VS Code, Claude Desktop and ChatGPT installed from their makers' releases, opened, updated and removed in the guest, and what does not work in each |
| [Nine apps from Void for the catalog](catalog-void-apps-2026-12-25.md) | Firefox, Vivaldi, Signal, Telegram, LibreOffice, GIMP, Kdenlive, Syncthing and Docker installed from Void's packages, opened, updated and removed in the guest, and why Blender failed to open |
| [Blender from the catalog](catalog-blender-2026-12-27.md) | Void's Blender opened from Software and the Command Launcher, a CPU render, what removal kept and how Cycles differs from Blender's own release |
| [Opening a Blender project](catalog-blender-files-2026-12-27.md) | A saved scene opened from Files, the drawer's file link request, the command line and a desktop action, and what happened without Base's wrapper |
| [Six apps from their makers, and Tailscale](catalog-makers-apps-2026-12-25.md) | Slack, Spotify, Zed, Cursor, Ollama and Tailscale installed, opened, updated and removed in the guest, and why Ghostty did not open there |
| [The catalog's web apps, and Google Chrome removed](catalog-web-apps-2026-12-26.md) | Discord, Zoom, WhatsApp, Microsoft Teams, Notion, Linear, Figma and Todoist installed, opened and removed in the guest with the address, browser and window ID of each, Google Chrome's removal, and why Tailscale's permission stays |
| [Cache folders the catalog's apps make](catalog-caches-2026-12-26.md) | The folders in `~/.cache` that Google Chrome, Claude Code and a third recipe's app make and their recipes had left out, how each is known, and the apps that were checked and left as they were |
| [Vendor apps on Base](vendor-apps-on-base-2026-11-30.md) | The three shipped recipes, Codex, Claude Code, and T3 Code, installed, started, listed, and removed in the graphical guest with `crowbar-install`, the command `crowbar vendor-apps` has since replaced; a second run shows Codex starting once its recipe takes Codex's package |
| [Google Chrome on Base](google-chrome-on-base-2026-11-30.md) | Google Chrome installed from Google's apt repository with `crowbar-install`, the command `crowbar vendor-apps` has since replaced, in the launcher with its icon, started with its user-namespace sandbox, listed, and checked for updates, on real hardware |
| [Google Chrome and the desktop's appearance](google-chrome-appearance-2026-12-18.md) | Google Chrome following the desktop's dark and light through the portal, live, for its window and web content; Chrome's own themes and modes, a theme extension, and what high contrast reaches, on real hardware; motion and accent are not served yet |
| [Radeon 610M record](../research/fulcrum-radeon-610m-2026-11-20.md) | The same machine with its integrated Radeon, on Mesa: the desktop flow, the GPU, the cursor plane, the monitor, and suspend |
| [RTX 5060 record](../research/fulcrum-rtx-5060-2026-11-20.md) | Base's image and Fulcrum on real hardware with NVIDIA's driver: the desktop flow, the GPU, the cursor plane, the monitor, and suspend |
| [NVIDIA suspend record](../research/nvidia-suspend-2026-11-21.md) | Base's image keeping NVIDIA's video memory across suspend, on the RTX 5060 machine |
| [Still desktop on the RTX 5060](../research/rtx-5060-still-desktop-2026-11-21.md) | A still desktop, locked and unlocked, drawing one frame a minute on the RTX 5060 machine |
| [Radeon 610M, after the fixes](../research/radeon-610m-rerun-2026-11-21.md) | The integrated Radeon again on `main` with the fixes: a still desktop, which GPU each app draws on, the monitor unplugged, and locked across suspend |
| [Lever's footprint](../research/lever-footprint-2026-11-25.md) | Lever's idle memory (4.27 MiB) and start-to-answer time (9 ms warm, 20 ms cold) under runit in the VM, against 50 MiB and 1 second |

Dated validation pages and their assets stay unchanged. Historical commands in
them are evidence, not supported setup instructions. Current Base work uses the
[Void lab](../../lab/void/README.md).
