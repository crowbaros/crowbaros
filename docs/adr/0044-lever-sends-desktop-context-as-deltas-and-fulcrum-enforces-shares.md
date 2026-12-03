# Lever sends desktop context as deltas, and Fulcrum enforces shares

**Status:** accepted on December 1, 2026, by Jim Martin. It settles the desktop context, share, allowance, and capture parts of [ADR 0036](0036-lever-drives-the-harnesses-a-person-has-and-crowbaros-builds-none.md) that were left open when [ADR 0035](0035-fulcrum-draws-every-ask-and-holds-what-the-agent-may-take.md) was withdrawn. [ADR 0046](0046-the-agent-uses-a-shared-window-with-a-pointer-of-its-own.md) adds the use share, and allows Lever's input tools under one as this record allows the capture tools. [ADR 0047](0047-fulcrum-holds-each-windows-tree-and-the-agents-ops-and-frames-share-one-wayland-wire.md) moves a capture's encoding to Lever, lets one be lossy above a budget, and gives a stream of frames a standing outline.

Today, every message and steer sent from the Agent's surface fetches a point-in-time snapshot from Fulcrum and prepends the entire `<desktop-context>` block — every workspace, every window's title and app ID without its window ID, and every display's pixel coordinates and scale — to the harness prompt. On every round trip in a thread, the same block is repeated verbatim even when nothing on the desktop moved. Meanwhile, Lever has no Model Context Protocol (MCP) tool for a harness to inspect the desktop on demand, and no path for the person to share window contents, the clipboard, or the primary selection with a thread at start or mid-conversation.

The [vision](../VISION.md) holds two lines at once: the Agent is always at the person's side on the desktop, and it never looks inside a window or reads the clipboard without a share. Making desktop context genuinely useful without repeating it on every turn — and making shares intuitive both when starting a thread and during work — requires a coherent split across Fulcrum, Lever, and the shell.

## The decision

### Two-layer desktop context

- **Ambient push is lean and delta-based.** For turns sent from the Agent's surface, Lever pushes a compact fenced `<desktop-context>` baseline on the first turn of a harness session (and after a session reset, project handoff, harness switch, or Lever restart): current workspace, the active window (`id`, `app_id`, `title`), and open windows by workspace (with their actionable `id`s). Displays, window geometry, layout mode, and attention flags are left out of ambient push.
- **Unchanged turns carry nothing.** Lever tracks the desktop snapshot last seen by each active harness session `(thread_id, harness_session_id)` in memory. Subsequent drawer turns and steers send only the delta (workspace switch, active window change, windows opened, closed, moved, or retitled), and send no `<desktop-context>` block at all when nothing changed. Queued messages compute their ambient delta at drain time so they are never stale; explicit one-shot shares remain bound to what the person attached on send.
- **Full desktop state is on demand over MCP.** Fulcrum's `snapshot` on the agent socket adds `pointer_display` and, per window, its `display`, `mode` (tiled, floating, maximized, fullscreen), `rect`, and `attention`. Lever exposes this through a read-only `desktop_context` tool on the `crowbar` MCP server. Calling `desktop_context` also updates Lever's last-seen snapshot for that session so the next turn does not repeat what the harness just read.
- **Terminal clients (`crowbar-agent`) stay pull-only.** Messages over the person socket carry no automatic desktop push by default; their threads still have the `desktop_context` MCP tool when asked.

### Shares, allowances, and captures

- **What a share unlocks.** A share gives a thread access to one or more of:
  - a visual PNG capture of a window or a display, rendered by Fulcrum without the Agent's surface, the mark, or ask cards;
  - the clipboard (UTF-8 text or PNG image);
  - the primary selection (highlighted UTF-8 text).
  Structured app context (such as an accessibility tree or app-reported paths) can plug into the same share model later without changing the person's gesture.
- **Thread-level allowances and one-shot shares live in the composer.** Both on a new thread and in an open thread, the drawer's composer offers compact Share controls for **Window** and **Clipboard** (with primary selection included when present). Toggling an allowance attaches a fresh share on that message and allows the harness to pull fresh captures or clipboard reads via MCP (`capture_window`, `capture_display`, `read_clipboard`, `read_selection`) for the rest of the thread; one-shot shares attach once for a single turn.
- **A window allowance pins to one window.** Toggling **Window** defaults to the active window behind the Agent's surface and pins to that window's ID (showing its name on the chip, with a switcher for another window or a display). It never silently follows keyboard focus onto another window, and ends automatically if the pinned window closes.
- **An unshared tool call pauses for an inline share card.** When a harness calls `capture_window`, `capture_display`, `read_clipboard`, or `read_selection` on a thread without an active allowance, Lever pauses the tool call and shows an inline card in the drawer (`Share once`, `Allow for this thread`, `Not now`). Once the person answers, the shell grants the share to Fulcrum and the tool call completes in the same turn. When the desktop is locked or no drawer is attached, the tool returns a clear error telling the Agent to ask the person.

### Trust boundary and enforcement

- **Fulcrum enforces every share and allowance.** The shell reports each grant and revocation over its trusted control socket, scoped to a thread ID and target (window ID, display name, or clipboard/selection). Fulcrum accepts a grant only when it saw real human input — real pointer or real keyboard — on the Agent's surface, rejecting input from the Agent's virtual pointer or keyboard.
- **Fulcrum refuses when ungranted or locked.** Capture and clipboard ops on Fulcrum's agent socket fail without a matching active share or allowance (unless YOLO mode is on), and always fail while the desktop is locked. Allowances live in Fulcrum's memory alone and end when toggled off, when a pinned window closes, when the thread is archived or deleted, or when Fulcrum, Lever, or the machine restarts.
- **Every take is visible.** On each capture take, Fulcrum draws a brief accent outline (~1.5s) around the captured window or display. Fulcrum reports active allowances and live takes to the shell so the mark shows `looking` while an allowance is active and highlights on each take.

### Harness delivery, permissions, storage, and UI

- **Delivery and bounds.** Clipboard text and primary selection are capped (64 KiB with a truncation notice) and wrapped in escaped untrusted-content fences when pushed on a turn, or returned as text from MCP. Captures and clipboard images are encoded as PNG and downscaled to at most 1920px on the longest edge. Lever sends native ACP `ContentBlock::Image` when the harness advertises `prompt_capabilities.image`, and MCP `image` content blocks on tool pulls; when a harness does not advertise image prompt blocks, Lever writes a `0600` PNG in volatile `$XDG_RUNTIME_DIR/crowbar-lever/captures/` and passes its path.
- **No double-prompt in `ask-first` mode.** OpenCode's `ask-first` mode allows read-only `crowbar_desktop_context` and the Fulcrum-guarded share tools (`crowbar_capture_window`, `crowbar_capture_display`, `crowbar_read_clipboard`, `crowbar_read_selection`) by default unless the person's own OpenCode rules say otherwise, so Fulcrum's share boundary is the single gate. Mutating `crowbar_*` tools (`crowbar_make_project` and future window or settings actions) remain `ask`.
- **SQLite never archives raw clipboard or captures.** Lever's database records ambient baseline or delta metadata only on turns that carried it (`NULL` when unchanged), and records only lightweight audit metadata for shares and takes (kind, target window/app, MIME type, byte count, timestamp) — never raw clipboard text or image bytes. Temporary capture files live strictly in volatile `$XDG_RUNTIME_DIR` and are removed on thread archive/delete, TTL expiry, or Lever exit.
- **The drawer shows context inside the turn's work strip.** The per-turn `"No desktop context"` line and per-message ambient toggle are removed. MCP context and share pulls appear as readable acts in the turn's work list so the person can see when the harness inspected the desktop in its reasoning; pushed baselines, deltas, and attached shares appear only on turns that carried them, tucked into the same work header and expandable on demand.

## Considered Options

- **Pull-only desktop context (no ambient push).** Saves tokens on Turn 1. Rejected: simple gestures like summoning the drawer and saying *"move this window"* or *"what is this app?"* would always pay an extra model round trip just to learn which window is focused.
- **Lever-only enforcement for shares.** Faster to build without changing Fulcrum's trusted shell channel. Rejected: Lever runs as the person's account, so any program running as the person could hit Fulcrum's agent socket and take captures or read the clipboard without the person acting in the drawer.
- **Follow keyboard focus on a window allowance.** Saves picking a window if the person moves around. Rejected: switching to a password manager or private tab while a thread works would silently expose its contents.
- **Fail immediately on unshared capture/clipboard tool calls.** Simpler than pausing an MCP call for an inline card. Rejected: forces the person into an extra turn to toggle a switch and re-prompt whenever they forget to share up front.
- **Verify shares on real pointer clicks alone (as withdrawn ADR 0035 proposed).** Rejected: breaks keyboard-first use of the composer Share controls and inline Share cards. Accepting real human pointer or keyboard input preserves the boundary against synthetic Agent input while staying keyboard-accessible.
- **Persist shared captures and clipboard payloads in SQLite.** Would let old threads render past screenshots across reboots. Rejected: silently archives passwords, tokens, and private screens to disk forever.

## Consequences

- Fulcrum gains offscreen/compositor PNG capture for windows and displays, clipboard/selection reads on the agent socket, real-input share verification on the shell control channel, and a transient capture-outline overlay.
- Lever gains per-session delta tracking, five new read/share MCP tools (`desktop_context`, `capture_window`, `capture_display`, `read_clipboard`, `read_selection`), paused MCP tool execution for inline share cards, and ACP/MCP image payload handling with a volatile `$XDG_RUNTIME_DIR` fallback.
- Old turns in the drawer no longer render screenshots or raw clipboard text after a restart; they retain the audit metadata showing what was shared and when.
- Window IDs exposed in ambient context and `desktop_context` establish the stable handle format that Milestone 4 window-action tools will take.
