# Delivering remote access and mobile control

[Tracker #1636](https://github.com/crowbaros/crowbaros/issues/1636) holds the
implementation issues for the [remote access plan](remote-access.md). Each row
describes one pull-request-sized outcome, its prerequisites and the acceptance
checks that close it. R numbers refer to decisions in
[remote-access.md](remote-access.md).

[How this fits existing work](#how-this-fits-existing-work) ·
[1. Foundation](#1-foundation) · [2. Host service](#2-host-service) ·
[3. CLI and Tailscale](#3-cli-and-tailscale) ·
[4. Companion mobile app](#4-companion-mobile-app) ·
[5. Desktop Settings follow-up](#5-desktop-settings-follow-up) ·
[First milestone walkthrough](#first-milestone-walkthrough)

Start with **1a** ([#1637](https://github.com/crowbaros/crowbaros/issues/1637)).
Phase 1 (**1a → 1b → 2a → 3a**) lands and verifies `crowbar-remote` and the
`crowbar remote` CLI over Tailscale in `crowbaros/crowbaros`. Once **3a**
([#1640](https://github.com/crowbaros/crowbaros/issues/1640)) merges, Phase 2
(**4a → 4b**) in `crowbar-mobile` and the v1.1 desktop Settings follow-up
(**5a**, [#1643](https://github.com/crowbaros/crowbaros/issues/1643)) can
proceed in parallel.

## How this fits existing work

| Area | Reuse and boundary |
| --- | --- |
| Lever wire contract | `crowbar-remote` connects as an ordinary local client on Lever's person socket (`/run/user/<uid>/crowbar-lever/person`) and translates a narrow, versioned remote allowlist to `crowbar_protocol::lever`. Lever's single-threaded loop stays free of HTTP, WebSocket and remote auth concerns. |
| Agent isolation | Mirror `crowbar-recorder`: check `SO_PEERCRED` and refuse any caller inside Lever's control group on `crowbar-remote`'s local control socket, and list all `crowbar remote` actions under `person_only` in `crowbar-actions` so Lever exposes no remote-control MCP tools. |
| Fulcrum authority | Leave Fulcrum and `crowbar-root-helper` untouched in v1. Pending root asks appear read-only as *"Waiting on desktop"*; desktop window shares remain desktop-only. |
| Base image size | Ship `crowbar-remote` as an opt-in runit service (`disabled` by default, loopback-only when enabled). Do not bundle `tailscale` into Base; detect and drive the user's installed `tailscale` CLI. |
| Companion repo | Keep mobile Expo/React Native tooling in `crowbar-mobile` (`packages/contracts`, `packages/client-runtime`, `apps/mobile`), verified against golden wire fixtures exported from `crowbaros/crowbaros`. |
| Future OS controls | Reserve `/api/v1/system/*` routes and `os:read` / `os:operate` scopes so machine status, services, Quick Settings, lock/sleep and Transfer extend the same bridge and auth model in v2. |

## 1. Foundation

[R01–R08, R11–R12, R17, R19](remote-access.md#protocol-authentication-and-trust)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1637](https://github.com/crowbaros/crowbaros/issues/1637) **1a. Amend Vision and Architecture and define the remote wire contract** | Existing `docs/VISION.md`, `docs/architecture.md` and `crowbar-protocol` | `docs/VISION.md` ("Away from the desk") and `docs/architecture.md` document `crowbar-remote`, its sockets, trust model and crate layering and pass `cargo xtask`. Versioned remote wire types (`/api/v1/auth/*`, `/api/v1/lever/*`, `/ws/v1`, reserved `/api/v1/system/*`), capability scopes, machine identity and sequence/resync envelopes round-trip with golden fixtures and unit/property tests (plus Kani harnesses where practical). |
| [#1638](https://github.com/crowbaros/crowbaros/issues/1638) **1b. Build pairing, P-256 DPoP sessions, scoped authorization and WS tickets** | 1a ([#1637](https://github.com/crowbaros/crowbaros/issues/1637)) | Unit and property tests prove single-use 5-minute pairing grants (hashed at rest), narrowing-only scope intersection, P-256 DPoP proof verification and `jti` replay rejection, 30-day inactivity expiry, in-place renewal, immediate revocation, proof-key-bound single-use WS tickets, strict per-operation scope checks and zero leaked secrets in storage or logs. |

## 2. Host service

[R01–R04, R09–R11, R13–R16, R20–R22](remote-access.md#service-architecture-and-boundaries)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1639](https://github.com/crowbaros/crowbaros/issues/1639) **2a. Build the crowbar-remote service, HTTP/WS server and event ring buffer** | 1b ([#1638](https://github.com/crowbaros/crowbaros/issues/1638)) | Opt-in loopback-only runit service connects to Lever's person socket, survives Lever restarts and serves multiple concurrent clients over `/api/v1/*` and `/ws/v1`. Integration tests prove cursor replay across disconnects, snapshot resync on ring-buffer gap, bi-directional `Seen`/unread sync, streaming turns, `ReadText`, `TurnChanges`, bounded read-only image fetch, `Send`/`Stop`/`Answer`/`AnswerSecret`, model/effort/mode, `Rename`, `Archive`, read-only desktop-waiting root asks and normal operation while locked. |

## 3. CLI and Tailscale

[R03, R06, R09, R12, R17, R19](remote-access.md#protocol-authentication-and-trust)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1640](https://github.com/crowbaros/crowbaros/issues/1640) **3a. Add person-only crowbar remote CLI and Tailscale Serve integration** | 2a ([#1639](https://github.com/crowbaros/crowbaros/issues/1639)) | `crowbar-remote`'s local control socket refuses callers inside Lever's cgroup and `crowbar describe` marks all `remote` actions `person_only`. Unit/fixture tests cover `tailscale status` / `tailscale serve` parsing, configurable HTTPS port collision detection, missing HTTPS/operator-permission guidance and clean teardown leaving unrelated routes intact. End-to-end verification over Tailscale HTTPS proves `enable`, `pair` (QR + `crowbar://pair` + manual code, `--read-only`), `devices`, `revoke` and `name`. |

## 4. Companion mobile app

[R02, R07, R12–R23](remote-access.md#sync-coexistence-and-mobile-architecture) · Companion repo `crowbar-mobile`

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1641](https://github.com/crowbaros/crowbaros/issues/1641) **4a. Scaffold crowbar-mobile workspace, contracts and client-runtime** | 3a ([#1640](https://github.com/crowbaros/crowbaros/issues/1640)) | pnpm workspace (`packages/contracts`, `packages/client-runtime`, `apps/mobile`) validates `packages/contracts` against `crowbar-remote`'s golden fixtures. Runtime tests prove pairing exchange, P-256 DPoP signing, short-lived WS tickets, foreground resume probing, cursor replay and snapshot resync, SQLite caching of threads/turns/drafts, explicit-only mutation retries and live integration against `crowbar-remote`. |
| [#1642](https://github.com/crowbaros/crowbaros/issues/1642) **4b. Build Crowbar Expo Dev Client pairing, thread list and live Lever UX** | 4a ([#1641](https://github.com/crowbaros/crowbaros/issues/1641)) | Local Xcode build (paid Apple Developer + `PERSONAL_TEAM=1` fallback) installs on a physical iPhone with CrowbarOS `DESIGN.md` palettes and typography on native iOS chrome. End-to-end iPhone walkthrough over Tailscale HTTPS verifies QR and manual pairing, project-grouped thread list, live streaming, folded work/subagents, `ReadText`, `TurnChanges`, read-only images, reply/steer/stop, new threads, model/effort/mode, rename/archive, harness prompts, masked non-cached `AnswerSecret`, read-only desktop root-ask badges, offline cached reads and locked-desktop operation. |

## 5. Desktop Settings follow-up

[R09, R12, R23](remote-access.md#protocol-authentication-and-trust) · Post-v1 (v1.1)

| Issue | Needs | Acceptance check |
| --- | --- | --- |
| [#1643](https://github.com/crowbaros/crowbaros/issues/1643) **5a. Add Remote Access controls and pairing QR to Settings** | 3a ([#1640](https://github.com/crowbaros/crowbaros/issues/1640)) | Settings enables/disables `crowbar-remote`, configures port and display name, renders a working 5-minute pairing QR code (default and read-only scopes) and revokes paired devices immediately. Gallery and desktop checks verify Light/Dark contrast, keyboard navigation, AccessKit labels and clear Tailscale error states. |

## First milestone walkthrough

**Needs 1a–4b.** Verify Phase 1 over Tailscale before starting Phase 2, then
run the full end-to-end walkthrough from a physical iPhone:

1. On a CrowbarOS machine with Tailscale signed in and HTTPS enabled, run
   `crowbar remote status` (confirms disabled) and `crowbar remote enable`
   (confirms loopback bind + `tailscale serve` HTTPS URL on a free port without
   disturbing existing port-443 holders).
2. From an Agent thread, verify `crowbar remote` actions do not appear in the
   MCP tool list and that invoking the control socket from inside Lever's
   control group is refused.
3. Run `crowbar remote pair` and scan the terminal QR code from the **Crowbar**
   iPhone app (and separately verify paste-URL / manual host+code pairing and
   `--read-only` scope enforcement).
4. Start a new thread from the iPhone (picking project, harness instance, Model
   and effort), watch streaming tokens and folded work/subagent rows live,
   steer or stop a turn, and verify the desktop Agent drawer reflects the same
   thread and bi-directional `Seen`/unread state immediately.
5. Open a desktop-started thread containing long command output, file changes
   and an inline/generated image: expand `ReadText`, inspect `TurnChanges` and
   view the image read-only.
6. Trigger a harness question/permission prompt and an external `AnswerSecret`
   prompt: answer both from the phone and confirm the secret never appears in
   local SQLite, transcripts or host logs. Trigger a Fulcrum root ask and
   confirm it displays read-only as *"Waiting on desktop"* with no remote
   approve action.
7. Lock the CrowbarOS desktop and confirm thread listing, streaming and
   replying continue uninterrupted from the phone.
8. Switch Wi-Fi to cellular (and background the app for a minute): confirm
   cached read-only browsing while offline, clean cursor replay or snapshot
   resync on return, and a clear offline/asleep state when the machine is
   unreachable.
9. Run `crowbar remote revoke <id>` on CrowbarOS and confirm the iPhone's
   active WebSocket closes immediately and further requests fail authentication
   until re-paired.
