# Capabilities and specialized Models in Lever

Ask Claude Code for a hero illustration, ask Codex to restyle a screenshot, or
open Theme Studio and generate an original wallpaper. The person should not
have to switch harnesses, wire up a separate MCP server per harness, or
duplicate API keys across tools to reach an image Model.

**Design for delivery.** The [vision](../VISION.md#capabilities-and-specialized-models)
sets the product direction. The [architecture guide](../architecture.md#capabilities-and-specialized-models)
sets ownership, isolation and trust boundaries. The 24 decisions below map to
the [delivery plan and acceptance checks](lever-capabilities-issues.md).
[Tracker #1442](https://github.com/crowbaros/crowbaros/issues/1442) follows
the work on GitHub.

[What exists today](#what-exists-today) · [Model and vocabulary](#model-and-vocabulary) ·
[Providers and credentials](#providers-and-credentials) · [Routing and execution](#routing-and-execution) ·
[Image generation contract](#image-generation-contract) · [Permissions, privacy and Stop](#permissions-privacy-and-stop) ·
[Outputs and surfaces](#outputs-and-surfaces) · [Theme Studio integration](#theme-studio-integration) ·
[Delivery standard](#delivery-standard)

## What exists today

Lever drives four named harnesses—OpenCode, Claude Code, Codex and
Antigravity—plus generic ACP harnesses. Their image-generation capabilities
differ sharply:

| Harness | Built-in native image generator today |
| --- | --- |
| Antigravity | The [verified CLI](lever-antigravity-images-2026-12-19.md) offers the native `generate_image` tool using its existing sign-in |
| Codex | None built in; requires an external skill or MCP server |
| Claude Code | None built in; Anthropic offers no image generation Model |
| OpenCode | None built in; requires an external skill, tool or MCP server |
| Generic ACP | Depends on the server |

[Theme Studio and `crowbar theme artwork`](../appearance/architecture.md#agent-artwork)
ask Lever which Provider or Harness and Model will receive a wallpaper
request. They share a private review draft. Keeping the image and applying
it to the desktop are separate choices.

Lever provides a Secret Service keyring integration ([`lever/src/keyring.rs`](../../lever/src/keyring.rs)),
a cross-harness `crowbar` MCP bridge ([`lever/src/mcp.rs`](../../lever/src/mcp.rs)),
an ephemeral non-thread harness runner ([`lever/src/service/titles.rs`](../../lever/src/service/titles.rs)),
bounded image validation and thumbnails ([`lever/src/attachments.rs`](../../lever/src/attachments.rs))
and a `SO_PEERCRED`-checked person socket serving `crowbar-agent`, Lever
Settings and `crowbar-actions`.

## Model and vocabulary

CrowbarOS still builds no coding harness and keeps ordinary threads with the
harnesses the person installs. For specialized work that harnesses do
not uniformly offer—starting with image generation—Lever adds a capability
layer backed by **both** capable harnesses and configured specialized
Providers.

- **C01. Two backing paths under one capability.** A Lever **Capability**
  (starting with `image_generation`) can be satisfied by either an eligible
  **Harness instance** that offers it natively or a configured **Provider**
  and **Model** that Lever calls directly. Callers use one operation regardless
  of which path runs underneath.
- **C02. Separate Providers from Capability slots.** A **Provider** holds an
  endpoint protocol, base URL, optional Model list and keyring credential
  reference. A **Capability** slot selects which Harness or Provider + Model
  handles one specialized job. Build only `image_generation` first, while
  keeping the schema ready for future capabilities (such as speech-to-text,
  text-to-speech or embeddings) to share the same Provider credentials without
  duplicating keys.
- **C03. Keep existing glossary terms.** A **Harness** remains a program that
  runs sessions and tools; a **Provider** serves Models (either to a harness
  or directly to Lever for specialized capabilities); a **Model** is any
  language or specialized model called by a harness or by Lever. Amend
  [GLOSSARY.md](../../GLOSSARY.md), [docs/VISION.md](../VISION.md) and
  [docs/architecture.md](../architecture.md) alongside this plan.

## Providers and credentials

- **C04. Two direct protocols in v1.** Support two direct HTTP protocols off
  Lever's event loop using the workspace's `ureq` + `rustls` stack:
  - **OpenAI Images API (`openai-images`):** `/v1/images/generations` for
    text-to-image and `/v1/images/edits` when reference images are supplied,
    with a configurable `base_url` and optional API key. One protocol covers
    OpenAI (`gpt-image-*`) and OpenAI-compatible local or LAN inference
    servers.
  - **Google Gemini image API (`google-gemini`):** `generateContent` with the
    `IMAGE` response modality (covering Gemini / Nano Banana image Models)
    for both text-to-image and multi-image editing or style reference.
- **C05. Secrets stay in the keyring.** Store Provider API keys in
  `gnome-keyring` through Lever's existing `SecretServiceKeyring` seam, never
  in `lever.json`, SQLite, thread transcripts or service logs. Removing a
  Provider deletes its keyring entry. A locked keyring fails closed with a
  clear message; local endpoints that need no API key run without reading the
  keyring.
- **C06. Explicit transport rules for custom endpoints.** Require HTTPS for
  public hosts by default; allow plain HTTP for loopback endpoints
  (`localhost`, `127.0.0.1`, `[::1]`) and show a clear notice in Lever
  Settings whenever a configured non-loopback `base_url` uses plain HTTP.

## Routing and execution

- **C07. Explicit default, unambiguous auto-default, never silent fallback.**
  For a thread, apply the folder limits in C23 to every candidate, including
  explicit requests. A project pin takes precedence over a global default
  within those limits. Global **Off** still wins.
  Resolve `capabilities.image_generation` in order:
  1. If the person set the slot to **Off**, refuse generation and explain how
     to enable it in Lever Settings.
  2. If the caller passes an explicit `provider` or `model` override (when
     permitted), resolve that exact configured target or refuse.
  3. If the person pinned a default Harness or Provider + Model in Lever
     Settings, always use it.
  4. If the slot is set to **Automatic** and exactly one enabled image-capable
     Harness or ready Provider exists, select it. If none exist, report
     unavailable; if two or more exist, report ambiguous and ask the person to
     pick a default in Lever Settings.
  5. If the selected target fails (auth, quota, network, timeout or bad
     output), return the specific error. Never silently substitute a different
     Provider or billing account (matching [Q48](lever-plan.md#q45-to-q52-limits-trust-and-recovery)).
- **C08. Harness-backed execution uses an ephemeral headless run.** When the
  resolved target is an image-capable Harness, Lever runs a short-lived,
  unsaved session on that Harness instance, following
  [`lever/src/service/titles.rs`](../../lever/src/service/titles.rs).
  The run executes in a private temporary staging directory (`0700`) with no
  Crowbar MCP bridge, no shell execution and no access to unrelated files. It
  receives only the explicit prompt and validated reference images, writes no
  thread record and creates no child row in the drawer. On completion, error,
  timeout or Stop, Lever ends the temporary session, asks for deletion
  where the Harness supports it and removes the staging folder.
  [Antigravity 1.6.1 or later](lever-antigravity-images-2026-12-19.md) exposes the
  native `generate_image` tool to an isolated agent. Its named
  `image-generator` subagent and `session/delete` are unavailable in this
  mode. Lever ends the process and removes its temporary home.
- **C09. In-thread native deferral rule.** When an Agent thread is already
  running on an image-capable Harness instance:
  - If the project's effective default for `image_generation` **is that same
    Harness instance**, omit or defer `generate_image` from that thread's `crowbar`
    MCP tool list so the harness uses its own native generator directly
    without spawning a second copy of itself (matching [Q7](lever-plan.md#q7-to-q13-who-can-take-a-task)).
  - If Lever's resolved default is a **different** Provider or Harness
    instance, expose `generate_image` on the `crowbar` MCP bridge and steer
    the thread to honor the person's Lever Settings choice.
  - Harnesses without native image generation (Claude Code, Codex, OpenCode,
    generic ACP) always see `generate_image` on the `crowbar` MCP bridge when
    an image-generation target is available.
- **C10. One Lever operation for every caller.** Lever owns the operation
  internally behind one state machine and worker pool:
  - **Agent threads** call `generate_image` over `crowbar-lever mcp-bridge`.
  - **Apps** (such as Theme Studio) and **CLI clients** (`crowbar-agent`,
    `crowbar-actions`) call `generate-image`, `capability-status` and
    `cancel-capability` directly over Lever's `SO_PEERCRED`-checked person
    socket without starting a thread.

## Image generation contract

- **C11. One unified operation for generation and editing.** Expose a single
  `generate_image` operation rather than splitting generation and editing into
  separate tools (following [Lever's defaults](lever-plan.md#defaults-for-building-lever)):
  - `prompt`: required bounded UTF-8 description.
  - `reference_images`: optional list (up to 4) of verified local image paths
    for image-to-image editing, iterative refinement or style conditioning.
  - `aspect_ratio` / `size`: optional portable aspect ratio or size presets
    (for example `1:1`, `16:9`, `4:3`, `3:4`, `9:16`, or explicit supported
    dimensions), mapped cleanly to each Provider or Harness without leaking
    Provider-specific flags into callers.
  - `output_path`: optional destination file path; when omitted, Lever writes
    into its private managed generated-images folder.
  - `provider` / `model`: optional explicit override naming a configured
    Provider or Harness and Model.
- **C12. Strict input and output validation.** Validate every input reference
  image (regular file, no unsafe symlink escape, magic-verified PNG/JPEG/WebP,
  bounded byte size and dimensions) before sending anything off the machine.
  Decode and verify every returned image payload (magic bytes, bounded
  dimensions and byte ceiling) and compute its SHA-256 digest before writing
  any file to disk.

## Permissions, privacy and Stop

- **C13. Mode-gated in Agent threads, never auto-allowed in Ask-first.**
  Sending a prompt or `reference_images` to an external Model is an
  irreversible external effect ([Q60](lever-plan.md#q53-to-q61-copies-integration-and-undo))
  that may incur API billing and send local pixels to a different Provider
  than the thread's own harness:
  - Keep `generate_image` **out** of `AUTO_ALLOWED_BUILTIN_TOOLS`.
  - In `ask-first` and `accept-edits` modes, the harness asks the person
    before execution, displaying the resolved **Provider or Harness**,
    **Model**, **prompt**, every **`reference_images`** path and the
    **output path**.
  - In `full-access` mode, the call runs without prompting.
  - In read-only and `plan` threads, Lever refuses
    `generate_image` unconditionally before reading files or making network
    calls.
- **C14. Explicit disclosure for direct person calls.** When the person
  invokes image generation directly from Theme Studio or the terminal, no
  Agent approval prompt is needed because it is the person's own act. The UI
  still displays which Provider or Harness and Model will receive the prompt
  and any chosen reference image before sending.
- **C15. Immediate cancellation and Stop.** Thread Stop, global
  `Super+Escape` Stop, caller cancellation (`cancel-capability`), client
  disconnect and worker timeouts abort any in-flight HTTP request or ephemeral
  harness run immediately. Late responses are discarded and never write files
  or emit thumbnails.
- **C16. Non-secret audit record.** Record each completed or failed
  `generate_image` act in the thread record with target Provider/Harness,
  Model, output path (when written), dimensions, digest and outcome. Never
  store API keys, share-fenced content or unapproved raw image bytes in
  SQLite or logs.

## Outputs and surfaces

- **C17. Managed storage and atomic writes.** Write validated output images
  atomically (`0700` directories, `0600` files) either to the requested
  `output_path` or to Lever's managed directory
  (`<store_dir>/generated-images/`). Return structured metadata (`path`,
  `mime_type`, `width`, `height`, `sha256`, `provider`/`harness`, `model`) to
  every caller.
- **C18. Vision feedback and inline drawer previews.**
  - For MCP callers, optionally include a bounded `McpImageBlock` alongside
    the JSON metadata so vision-capable harnesses can inspect the generated
    image and iterate on it directly.
  - For the Agent's surface (`crowbar-shell`), generate a compact bounded PNG
    thumbnail (≤240 px, matching [`lever/src/attachments.rs`](../../lever/src/attachments.rs))
    and deliver it over the surface socket on the act/turn so `crowbar-shell`
    never reads personal file paths directly. Clicking or activating the
    thumbnail opens the full image in Viewer through Base's launcher (with a
    clean fallback notice if the file was later moved or deleted).
- **C19. Accessible, theme-aware presentation.** Inline generated-image cards
  in the drawer and Provider/Capability controls in Lever Settings follow
  [DESIGN.md](../../DESIGN.md), work in narrow, wide, pinned and popped-out
  layouts in both light and dark themes, and provide full keyboard navigation
  and AccessKit labels.

### Recording and opening an inline preview

The worker makes the PNG from the decoded output before publishing the
original. The preview fits within 240 × 240 pixels and 256 KiB, including
when the original exceeds the MCP image block limit. An MCP completion
passes the verified metadata, captured Provider or Harness name and PNG
to `Recorder::image_act` through the pending image records. It writes the
act and image metadata together and broadcasts the committed act once. A failed
or cancelled call has no preview. An app calling `generate-image` outside
a thread gets its own result without a thread act.

The surface receives `generated_image` on `act` or `subagent-act` and on
the same act in `resume` and `read-turns`. It contains the image ID, source,
Model, original dimensions and MIME type, and `thumbnail_base64`. Lever
keeps the original path and digest private. SQLite holds the preview's
digest. Lever caches the PNG under
`<store_dir>/attachments/<thread>/generated/` with the thread's private
files and removes it on thread deletion. Reloading a thread checks the
preview's digest and works even if the original has moved. A missing or
replaced preview leaves the metadata and actions available.

Only the surface socket takes `open-generated-image`. The request names
the thread, image ID and target (`viewer` or `files`). A worker opens the
recorded file without following symbolic links, checks the byte count,
SHA-256 and file identity, then sends its path to the corresponding
desktop entry through Base's launcher. The `generated-image-launch` reply
echoes both IDs and reports `opened`, `missing`, `changed` or `unavailable`.
The [gallery check](../../lab/void/README.md#review-generated-images)
covers the card and its keyboard controls.

## Theme Studio integration

- **C20. Use Lever for wallpaper requests.** For the person,
  [`crowbar theme artwork`](../../libs/crowbar-actions/src/appearance/library/artwork.rs)
  and Theme Studio use `capability-status` and `generate-image` on
  Lever's person socket. An Agent can check `thread-image-status` for
  its own writable turn. The artwork action uses the destination and
  revision in the reply to prepare a same-turn offer for
  [returning the image](../appearance/architecture.md#agent-artwork).
  The Agent generates through the MCP bridge or the native tool under C09.
- **C21. Direct generation in Theme Studio with draft-review safety.** When
  Lever reports an available image-generation target, Theme Studio offers
  prompt-driven artwork generation directly (showing the target Provider or
  Harness and Model, supporting Cancel mid-generation, and staging results
  into the existing private `artwork` draft for review, Keep or Discard).
  Unreviewed artwork stays inside Theme Studio, stays out of portable export
  and never modifies the active desktop until kept and applied. The
  [wallpaper guide](../../base/desktop/skills/crowbaros/system.md#wallpaper-requests)
  describes the same review steps for an Agent request.

## Lever Settings and future scope

- **C22. Providers and Capabilities in Lever Settings.** Add Providers and
  Capabilities controls to Lever Settings (`apps/lever-settings`) so the
  person can add, edit and remove Providers, store or clear keyring secrets,
  and pick the **Image generation** default (**Automatic**, a specific
  Harness, a specific Provider + Model, or **Off**) with live sync over
  Lever's `watch` stream.
- **C23. Project limits in Stage 5.** A person can restrict image generation
  under **Lever Settings → Projects**. The
  [settings file](../../lever/README.md#settings-file-versions) stores
  [folder rules](../../lever/README.md#project-image-generation-limits)
  separately from global Providers and Capability choices. Intersect every
  applicable rule using the same folder checks as `project_delegation`.
  Use the authenticated thread's recorded working folder, including
  enclosing folders, symbolic links and a managed copy's original folder.
  Verify the folder identity for discovery, generation and approval, and
  again before sending the prompt. A missing folder or stale check blocks
  the call. An explicit override cannot widen the intersection or bypass
  global Off. Resolve the backend kind and verify the Model before
  deferring to a native Harness. Keep a missing target pinned and
  unavailable. Show the inherited limits, the local choice and the
  effective route together.

## Delivery standard

- **C24. Deliver in verifiable stages.** Ship Stages 1–4
  ([delivery plan](lever-capabilities-issues.md)) as the first usable
  milestone, with deterministic CI coverage (scripted local HTTP fixtures,
  scripted harnesses, mocked keyring and gallery/drawer checks) in every pull
  request and live provider/harness validation recorded separately without
  credentials or personal paths.
