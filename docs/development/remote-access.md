# Remote access and mobile control for CrowbarOS

Watch a running thread from across the room, steer an Agent turn while away
from the desk, answer a harness question or start a new thread from an iPhone
over Tailscale—with no cloud relay in the middle.

**Design for delivery.** The [vision](../VISION.md#remote-access) sets the
product direction. The [architecture guide](../architecture.md#remote-access)
sets service ownership, isolation and trust boundaries. The 23 decisions below
map to the [delivery plan and acceptance checks](remote-access-issues.md).
[Tracker #1636](https://github.com/crowbaros/crowbaros/issues/1636) follows
the work on GitHub.

[What exists today](#what-exists-today) ·
[Service architecture and boundaries](#service-architecture-and-boundaries) ·
[Protocol, authentication and trust](#protocol-authentication-and-trust) ·
[Sync, coexistence and mobile architecture](#sync-coexistence-and-mobile-architecture) ·
[v1 Lever scope and delivery](#v1-lever-scope-and-delivery)

## What exists today

Lever runs as a per-machine service under the person's account and speaks
length-prefixed JSON (`crowbar_protocol::lever`) exclusively over local Unix
sockets checked with `SO_PEERCRED`: `/run/crowbar-lever/surface` for the shell
and `/run/user/<uid>/crowbar-lever/person` for `crowbar-agent`, Lever Settings
and `crowbar-actions` ([architecture.md](../architecture.md#the-sockets)).

CrowbarOS already enforces strict boundaries that remote access must preserve:

- **Fulcrum owns trusted desktop decisions.** Root acts go through
  `crowbar-root-helper` and require a yes from physical input on the unlocked
  desktop, and desktop window shares are enforced by Fulcrum alone.
- **Agent isolation on person-only controls.** `crowbar-recorder` refuses any
  caller inside Lever's control group, and `crowbar-actions` marks sensitive
  commands `person_only` so Lever never turns them into Agent tools.
- **Base stays small.** Base does not bundle Tailscale or cloud relays; each
  CrowbarOS machine keeps its own Lever state and threads.

## Service architecture and boundaries

- **R01. Separate `crowbar-remote` service.** Run remote access as a dedicated
  CrowbarOS service under the person's account, talking locally to Lever's
  person socket (and later `crowbar-actions` for non-Lever OS controls),
  rather than adding HTTP, WebSocket or device-auth machinery to Lever's
  single-threaded loop.
- **R02. Two-repository split.** Keep `crowbar-remote`, the versioned remote
  wire contract, the `crowbar remote` CLI and the vision/architecture updates
  in `crowbaros/crowbaros`. Build the mobile client in a separate companion
  repository (`crowbar-mobile`) so mobile iteration stays decoupled from Base
  and Rust workspace guardrails.
- **R03. Opt-in, loopback-only service over user-installed Tailscale.** Ship
  `crowbar-remote` under runit with only the local control socket available
  by default. Bind strictly to `127.0.0.1` and connect to Lever only when
  the person enables remote access. Integrate with an already-installed
  `tailscale` CLI via `tailscale serve` on a configurable HTTPS port
  (avoiding silent port-443 collisions when another service holds port 443).
  Do not bundle `tailscale` into Base, do not fall back to plain HTTP on a LAN
  in v1, and run no cloud relay.
- **R04. Person-account authority only; Fulcrum stays desktop-only.** Keep v1
  strictly inside Lever's person-account authority. Fulcrum root asks and
  desktop window shares remain desktop-only and display read-only as
  *"Waiting on desktop"* on the phone. So does a question from one of Lever's
  own tools that the phone cannot show in full or may not decide
  ([which ones](../../lever/remote/README.md)). The phone answers the others.
  The person's CrowbarOS login/root
  password never travels through Lever or `crowbar-remote`.

## Protocol, authentication and trust

- **R05. Narrow, versioned HTTP and WebSocket protocol.** Expose a clean
  versioned surface—`/api/v1/auth/*`, `/api/v1/lever/*` and `/ws/v1`,
  reserving `/api/v1/system/*` for v2 OS controls—with explicit capability
  negotiation and an explicit v1 Lever operation allowlist rather than
  tunneling raw `crowbar_protocol::lever` frames directly over WebSocket.
  Later additions to v1 records travel as named features that a session
  negotiates, so an installed client keeps working when the host is newer.
- **R06. Transport is separate from authentication.** Treat Tailscale HTTPS
  strictly as the encrypted private network route, never as device identity or
  authorization. Every mobile device pairs explicitly and can be revoked
  individually from CrowbarOS without changing tailnet ACLs.
- **R07. One-time pairing grants, P-256 DPoP sessions and WebSocket tickets.**
  - Pairing issues a single-use, 5-minute grant. Its raw secret is returned
    once at creation and stored only as a cryptographic hash at rest in a
    private (`0700`/`0600`) state directory.
  - Exchanging a grant binds a persistent scoped session to a client-held
    P-256 DPoP key (`ES256`, private key stored in iOS Keychain). Missing or
    invalid proofs fail closed with no bearer fallback. Active sessions renew
    in place so live sockets stay connected; sessions unused for 30 days
    expire automatically.
  - Before upgrading `/ws/v1`, the client mints a short-lived, single-use,
    proof-key-bound WebSocket ticket over DPoP-authenticated HTTP so
    long-lived session tokens never appear in socket URLs or logs.
- **R08. Explicit capability scopes.** Enforce per-route and per-operation
  scopes from day one:
  - `lever:read`: inspect projects with their branches, copies, saved actions
    and notes, threads, turns, `ReadText`, `TurnChanges`,
    read-only images, activity, the commands a harness offers, delegated tasks
    and their evidence, and scheduled waits, and search saved messages.
  - `lever:operate`: start threads, upload attachments, send, steer, stop a
    turn, a background command or a group of tasks, take back a queued message
    or a task that waits to start, answer harness questions/permissions, update
    Model/effort/mode/switches, rename, archive and sync `Seen`/unread state, delete or
    finish a thread, ask for a new title, fork from a message, retry a failed
    turn and end a scheduled wait. Browse folders in the person's home, open,
    create, change, archive and restore projects, prepare a copy and run or
    stop a saved action.
  - `lever:secrets`: submit third-party `AnswerSecret` values.
  - `remote:manage`: list and revoke paired devices (never exposing raw
    secrets).
  - Reserved for v2: `os:read`, `os:operate`.
  `crowbar remote pair` defaults to `lever:read lever:operate lever:secrets`,
  offers `--read-only` (`lever:read` alone), and grant exchange can only
  narrow scopes, never widen them.
- **R09. `person_only` control and Lever cgroup isolation.** Guard
  `crowbar-remote`'s local Unix control socket with `SO_PEERCRED` and refuse
  any caller inside Lever's control group (matching `crowbar-recorder`). Mark
  every `crowbar remote` action `person_only` in `crowbar-actions` so Lever
  never exposes enabling, pairing or revoking remote access as an Agent tool.
- **R10. Monotonic-sequence event ring buffer and snapshot resync.** Maintain
  an in-memory ring buffer of recent broadcast deltas stamped with strictly
  increasing sequence numbers per server epoch. On reconnect, replay missed
  events from the client's last cursor when still retained, or send an
  authoritative snapshot resync on cursor gap, eviction or Lever restart.
- **R11. Stable machine identity and multi-machine readiness.** Give each
  CrowbarOS machine a stable generated machine ID and a human-readable
  display name (hostname by default, editable via `crowbar remote name`). Key
  all client storage, caches and connections by machine ID under the hood,
  while keeping v1 UX centered on one paired machine at a time with manual
  switching if more than one is paired.
- **R12. Pairing UX on host and phone.** Deliver `crowbar remote` CLI controls
  first (`enable`, `disable`, `status`, `pair`, `devices`, `revoke`, `name`),
  rendering a terminal QR code alongside a `crowbar://pair` link and copyable
  host + code for SSH or Universal Clipboard pairing. Support both camera QR
  scanning and paste-URL / manual host+code entry on the phone. Follow up
  with a desktop Settings panel in v1.1.

## Sync, coexistence and mobile architecture

- **R13. Companion pnpm workspace with shared `client-runtime`.** Structure
  `crowbar-mobile` as a pnpm monorepo (`packages/contracts`,
  `packages/client-runtime`, `apps/mobile`) using Expo / React Native (Custom
  Dev Client) and a 5-layer mobile shell (router, workspace shell, feature
  screens, design system, native) so iPhone, iPad, Android and a future web
  client share one protocol and state engine.
- **R14. Local SQLite cache and explicit-only mutation retries.** Persist
  machine registrations, project/thread lists, recent turns and unsent
  composer drafts in local SQLite for instant cold-open and read-only offline
  browsing. Keep transport health distinct from subscription sync state, probe
  live sockets on mobile foreground/resume (since iOS suspends sockets without
  close events), and never silently replay mutations on reconnect.
- **R15. Bi-directional desktop coexistence.** Treat every paired mobile
  device as a first-class Lever peer alongside the desktop Agent drawer and
  `crowbar-agent`: share `Seen`/unread state, live turn streaming and request
  resolution bi-directionally across multiple concurrent remote clients.
- **R16. Locked desktop works; sleep policy stays with Studio Settings.**
  Lever continues operating while the CrowbarOS desktop is locked, so remote
  control works normally when the person walks away (only Fulcrum root asks,
  desktop shares and the questions the drawer alone can answer wait for unlock). Leave idle suspend policy to Studio
  Settings and show a clear unreachable/asleep state on the phone when the
  machine stops answering.
- **R17. Paid Apple Developer signing with Personal Team fallback and standard
  Expo modules in v1.** Target local Mac Xcode builds under a paid Apple
  Developer Program account (1-year signing, internal TestFlight, unblocked
  for future native capabilities), while keeping a `PERSONAL_TEAM=1` build
  flag for free Apple IDs. Use standard Expo SDK modules (`expo-secure-store`,
  `expo-sqlite`, `expo-camera`, `expo-haptics`, `react-native-screens`,
  `@react-navigation/native-stack`, JS markdown/code blocks and iOS's built-in
  keyboard dictation), adding only a minimal native P-256 Keychain helper if
  needed for hardware-backed DPoP. Defer custom Swift/C++ markdown, diff,
  terminal and voice modules to v1.1+.
- **R18. CrowbarOS `DESIGN.md` identity on native iOS chrome.** Name the app
  **Crowbar** (`Crowbar Dev` for the Dev Client) with deep-link schemes
  `crowbar://pair` and `crowbar-dev://pair`. Apply CrowbarOS's
  [design system](../../DESIGN.md) palettes (Void `#080D12`, Abyss `#17212B`,
  Ice `#49D7E8`, Agent `#E781D2`, plus Light and Paper) and `Manrope` +
  `IBM Plex Mono` typography inside native iOS navigation headers and sheets.
  Keep v1 single-surface around Lever with no empty placeholder tabs.
- **R19. No background push in v1; clean v2 expansion path.** Skip background
  APNs push notifications and cloud relays in v1, relying on live updates
  while open and immediate resync on foreground. Keep `/api/v1/system/*` and
  `os:*` scopes reserved so machine status, services, Quick Settings,
  lock/sleep and Transfer fit without breaking v1 clients.

## v1 Lever scope and delivery

- **R20. Core thread loop and daily triage.** v1 delivers:
  - Thread list grouped by project with *"needs you"* and unread badges, plus
    archived-thread browsing.
  - Live streaming thread transcript with folded work and subagent rows.
  - Reply, steer, stop and starting a new thread (selecting project, harness
    instance, Model and effort).
  - Per-thread Model, effort and mode pickers, plus rename and archive.
- **R21. Rich read-only inspection of desktop-started threads.** Support
  expanding full command/tool output (`ReadText`), viewing changed-file
  summaries and counts (`TurnChanges`), and authenticated read-only viewing of
  inline and generated images (bounded bytes, checked against thread records
  with no arbitrary filesystem reads). The `diffs` feature adds the diff of
  each changed file (`ReadChanges`), in bounded pages and only for a file in
  the turn's changes. The `attachments` feature adds sending images, documents
  and quotes: bounded uploads staged in the host's private state under names it
  generates, with their metadata shown on each message. The `details` feature
  shows when each turn ran, what became of each permission, where a harness
  compacted its history, and why a turn failed with what the person can do
  about it.
- **R22. Harness requests and third-party `AnswerSecret`.** Support answering
  harness permission requests, structured/freeform questions and third-party
  `AnswerSecret` prompts (masked input over Tailscale HTTPS, never written to
  SQLite, transcripts or logs).
- **R23. Two-phase delivery and deferred v2 scope.** Execute in two phases:
  1. **Phase 1 (`crowbaros/crowbaros`):** Build the remote wire contract,
     `crowbar-remote`, its auth and sequence ring buffer, and the
     `person_only` `crowbar remote` CLI + Tailscale Serve integration
     (updating [architecture.md](../architecture.md) live service and socket
     tables as code lands), verified end to end over Tailscale.
  2. **Phase 2 (`crowbar-mobile`):** Build `packages/contracts`,
     `packages/client-runtime` and `apps/mobile` against the running bridge.

  Desktop Settings UI follows in v1.1.
  [Tracker #2107](https://github.com/crowbaros/crowbaros/issues/2107) then
  extends the host toward desktop parity, one feature at a time. File diffs,
  attachments and quotes, history search, thread deletion and Fork are part of
  it. A thread whose windows are still open is deleted only once they close,
  and the choice to end them stays on the desktop. The phone also manages
  projects, starts a thread in a copy and follows saved actions. It names
  folders from the person's home and reaches none outside it or below a hidden
  one. Cloning a repository, changing notes or saved actions and trusting copy
  setup stay on the desktop. Deferred from v1: Side conversations, council
  setup, undo/rollback, Lever Settings, background push, unified multi-machine
  fleet aggregation and `/api/v1/system/*` OS controls.
