# Delivering capabilities and specialized Models in Lever

[Tracker #1442](https://github.com/crowbaros/crowbaros/issues/1442) holds
the implementation issues for the [capabilities plan](lever-capabilities.md).
Each row describes one pull-request-sized outcome, its prerequisites and the
acceptance checks that close it. C numbers refer to decisions in
[lever-capabilities.md](lever-capabilities.md).

[1. Foundation](#1-foundation) · [2. Agent integration](#2-agent-integration) ·
[3. Desktop surfaces](#3-desktop-surfaces) · [4. Appearance integration](#4-appearance-integration) ·
[5. Project limits](#5-project-limits) · [First milestone walkthrough](#first-milestone-walkthrough) ·
[Evidence](#evidence-for-each-delivery)

Start with **1a** ([#1443](https://github.com/crowbaros/crowbaros/issues/1443)).
Once **1a** merges, **1b** (direct HTTP generation) and **3a** (Lever Settings
UI) can proceed in parallel. Once **2a** lands, **2b** (harness-backed
ephemeral runs) and **3b** (inline drawer thumbnails) can also proceed in
parallel. Stages 1–4 form the v1 milestone; Stage 5 is the planned follow-up
for per-project limits.

## How this fits existing work

| Area | Reuse and boundary |
| --- | --- |
| Keyring secrets | Reuse Lever's `Keyring` / `SecretServiceKeyring` seam (`lever/src/keyring.rs`) with a distinct attribute namespace for Provider credentials. Keep secret values out of `lever.json`, SQLite, wire watches and logs. |
| Ephemeral harness runs | Reuse the lifecycle and session-cleanup pattern from `lever/src/service/titles.rs` (`unsaved: true`, dedicated staging folder, no thread record, Stop and timeout teardown). Never pollute the thread list or delegation groups. |
| MCP bridge and mode checks | Reuse `crowbar-lever mcp-bridge` (`lever/src/mcp.rs`) and Lever's mode/thread-access enforcement (`lever/src/service/thread_access.rs`). Keep `generate_image` out of `AUTO_ALLOWED_BUILTIN_TOOLS`. |
| Inline drawer thumbnails | Reuse the bounded PNG thumbnail pipeline in `lever/src/attachments.rs` and `apps/shell` so `crowbar-shell` never reads personal file paths directly. |
| Appearance drafts | Reuse Theme Studio's existing private `artwork` draft review, Keep, Discard and portable-export exclusion in `libs/crowbar-actions/src/appearance/drafts/artwork.rs`. |
| Future modalities | Keep the Provider and Capability schema extensible so Voice (STT/TTS), embeddings and local inference reuse the same Provider records and keyring entries without redesigning `lever.json`. |

## 1. Foundation

[C01–C08, C10–C12, C15–C18, C23](lever-capabilities.md#providers-and-credentials)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1443](https://github.com/crowbaros/crowbaros/issues/1443) **1a. Configure Providers, keyring secrets and capability slots** | Existing `lever.json` and `SecretServiceKeyring` | Round-trip and validate `lever.json` with and without Providers (`openai-images`, `google-gemini`) and `capabilities.image_generation` (`auto`, Harness, Provider + Model, `off`). Verify keyring store/status/remove/delete-provider flows and locked-keyring failure with zero leaked secret bytes. Prove deterministic route resolution across 0, 1 and multiple targets, explicit pins and ambiguous `auto` without silent fallback. Verify `capability-status` and live `watch` updates on the person socket. |
| [#1444](https://github.com/crowbaros/crowbaros/issues/1444) **1b. Run OpenAI Images and Google Gemini image generation in Lever** | 1a ([#1443](https://github.com/crowbaros/crowbaros/issues/1443)) | Exercise a scripted local HTTP fixture server for OpenAI `/v1/images/generations`, OpenAI `/v1/images/edits` with reference images, custom `base_url` without auth, Gemini text-to-image and Gemini multi-image editing. Reject malformed, non-image and oversized responses before writing disk. Verify atomic private writes (`0700`/`0600`) to `output_path` and `<store_dir>/generated-images/`, exact metadata + SHA-256 return, explicit errors with no fallback, cancellation/disconnect discarding late replies, and `crowbar-agent` terminal invocation. |

## 2. Agent integration

[C06, C08–C15, C17, C19](lever-capabilities.md#routing-and-execution)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1446](https://github.com/crowbaros/crowbaros/issues/1446) **2a. Expose `generate_image` on the Crowbar MCP bridge with mode gating and Stop** | 1b ([#1444](https://github.com/crowbaros/crowbaros/issues/1444)) | Verify `ask-first` and `accept-edits` show resolved Provider/Harness, Model, prompt, every `reference_images` path and output path before running; denial executes nothing; `full-access` runs directly; read-only, review, Side and `plan` threads are refused before reading files or opening sockets. Verify structured return + optional `McpImageBlock`, immediate abort on thread Stop and `Super+Escape`, non-secret SQLite act attribution and updated `base/desktop/skills/crowbaros/` guidance. |
| [#1448](https://github.com/crowbaros/crowbaros/issues/1448) **2b. Support harness-backed image generation via ephemeral runs and in-thread deferral** | 1a ([#1443](https://github.com/crowbaros/crowbaros/issues/1443)), 2a ([#1446](https://github.com/crowbaros/crowbaros/issues/1446)) | Prove a scripted image-capable harness invoked from Claude Code, Codex, OpenCode, CLI or the person socket runs in a private staging directory, blocks unrelated shell/file tools, returns a validated image, writes zero thread records, cleans up its temporary session and staging folder, and aborts cleanly on Stop or timeout. Verify the in-thread deferral matrix: same harness omits/defers MCP `generate_image`; different Provider/Harness exposes MCP `generate_image`. Record a separate live check for the verified Antigravity CLI version. |

## 3. Desktop surfaces

[C02–C05, C16, C18–C19, C22](lever-capabilities.md#outputs-and-surfaces)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1445](https://github.com/crowbaros/crowbaros/issues/1445) **3a. Configure Providers and Capabilities in Lever Settings** | 1a ([#1443](https://github.com/crowbaros/crowbaros/issues/1443)) | Add, edit, save keyring secrets and remove `openai-images` (with plain-HTTP warning on non-loopback `base_url`) and `google-gemini` Providers. Switch `image_generation` across Automatic (unambiguous and ambiguous states), Harness, Provider + Model and Off with live sync. Inspect `--features gallery` scenes in light and dark themes for contrast, clipping, keyboard-only navigation, AccessKit labels and zero leaked secrets. |
| [#1449](https://github.com/crowbaros/crowbaros/issues/1449) **3b. Show generated image thumbnails inline in the Agent drawer** | 2a ([#1446](https://github.com/crowbaros/crowbaros/issues/1446)) | Verify Lever sends bounded ≤240 px PNG thumbnails over the surface socket without exposing personal paths to `crowbar-shell`. Inspect drawer renders in light and dark themes at narrow (360 px) and wide layouts. Activate a thumbnail by pointer and keyboard to open the full image in Viewer through Base's launcher; delete the file and confirm a clean missing-file notice after restart. |

## 4. Appearance integration

[C20–C21](lever-capabilities.md#theme-studio-integration)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1450](https://github.com/crowbaros/crowbaros/issues/1450) **4a. Migrate Theme Studio and `crowbar theme artwork` to Lever capabilities** | 1b ([#1444](https://github.com/crowbaros/crowbaros/issues/1444)), 2a ([#1446](https://github.com/crowbaros/crowbaros/issues/1446)), 2b ([#1448](https://github.com/crowbaros/crowbaros/issues/1448)) | Exercise `crowbar theme artwork` and Theme Studio across unavailable, ambiguous, Provider-backed and Harness-backed states without any `imagegen` slash-command probe. Verify prompt entry, explicit Provider/Harness and Model disclosure, Cancel mid-generation leaving no draft or desktop change, private draft review, Keep, Discard and portable-export exclusion. Update `docs/appearance/architecture.md` and `base/desktop/skills/crowbaros/system.md`. |

## 5. Project limits

[C23](lever-capabilities.md#lever-settings-and-future-scope) · Post-v1 follow-up

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1447](https://github.com/crowbaros/crowbaros/issues/1447) **5a. Restrict or override capabilities per project folder** | 1a ([#1443](https://github.com/crowbaros/crowbaros/issues/1443)), 3a ([#1445](https://github.com/crowbaros/crowbaros/issues/1445)) | Pin a sensitive project folder to a local Provider or `off`. Verify threads in that folder and its subfolders (including via symlinks and explicit per-request overrides) cannot reach blocked cloud Providers. Verify enclosing folder limits win over looser subfolder settings and Lever Settings shows effective vs. inherited rules with keyboard navigation. |

## First milestone walkthrough

**Needs 1a–4a.** Run with a local scripted HTTP fixture server and scripted
harnesses (no live cloud spend required in CI). Record live Provider and
Antigravity runs separately.

1. Start with no Providers configured and only OpenCode enabled. Check
   `crowbar-agent` capability status and Theme Studio: both report image
   generation unavailable and point to Lever Settings (and local procedural
   **Generate** in Theme Studio).
2. Enable an image-capable Harness (scripted Antigravity) with
   `image_generation` on **Automatic**. Verify status resolves unambiguously
   to that Harness.
3. Open a thread on Claude Code (or OpenCode) in `ask-first` mode and ask for
   an image. Confirm Lever shows an approval request naming the Harness,
   prompt and output path. Deny it once and verify no ephemeral session starts
   and no file is written. Approve on the second try; verify an ephemeral
   session runs, produces a validated PNG, leaves zero child threads in the
   drawer and renders an inline thumbnail that opens in Viewer.
4. Open a thread on the image-capable Harness itself while it is the selected
   target. Confirm Lever omits/defers `generate_image` from that thread's MCP
   tool list so it uses its native generator without double-spawning.
5. In Lever Settings, add an `openai-images` Provider pointing to the local
   fixture server and a `google-gemini` Provider with a keyring secret. Verify
   `Automatic` now reports **ambiguous** and refuses to guess until the person
   pins a default.
6. Pin the `google-gemini` Provider + Model as the default. Run a
   text-to-image call and a follow-up edit passing the first file in
   `reference_images` from a thread on Antigravity: confirm Lever now exposes
   `generate_image` via MCP and routes to the pinned Provider instead of
   Antigravity's native generator.
7. Trigger a slow generation and press Stop (and separately `Super+Escape`):
   confirm the in-flight worker aborts immediately and a late response writes
   no file.
8. Open a delegate limited to reading and a `plan`-mode thread and attempt
   `generate_image`: confirm Lever refuses both before reading any reference
   file or opening any HTTP connection.
9. Open Theme Studio, enter a wallpaper prompt, verify the UI discloses the
   active Provider and Model, cancel one run mid-flight (no draft created),
   complete a second run into **Drafts**, inspect it in Theme Studio, confirm
   the active desktop is unchanged, then test **Keep** and **Discard**.
10. Restart Lever and the shell. Confirm configured Providers, keyring status,
    Capability default and inline drawer thumbnails survive restart cleanly.

## Evidence for each delivery

Follow the [repository checks](../../AGENTS.md#checks), the
[architecture guardrails](../architecture.md#guardrails) and the
[Lever defaults](lever-plan.md#defaults-for-building-lever).

- **Deterministic behavior in CI.** Cover settings validation, keyring
  semantics (`MemoryKeyring` / `LockedKeyring`), routing resolution, local
  HTTP protocol adapters, image decoding/limits, mode gating, cancellation and
  ephemeral harness cleanup with deterministic unit, property and integration
  tests. Add Kani harnesses where practical for pure validation and routing
  invariants.
- **Graphical checks.** Run gallery and scripted desktop checks
  ([`lab/void/README.md`](../../lab/void/README.md#check-a-desktop-change))
  for Lever Settings (3a), the Agent drawer (3b) and Theme Studio (4a) in
  light and dark themes, narrow and wide layouts, and keyboard-only
  navigation.
- **Live validation.** Keep live API and live Antigravity runs out of CI.
  Record tested revisions, harness versions and observed outcomes in dated
  notes under `docs/development/` using synthetic prompts and omitting API
  keys, personal paths and machine details.
