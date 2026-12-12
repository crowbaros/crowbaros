# Lever with a signed-in Antigravity CLI

On December 12, 2026 UTC, Lever at `cb3ccb6d9` ran a thread through the
installed Antigravity CLI 1.5.28. **Separate settings folders kept separate
session lists. Both could use the same desktop sign-in.** Check the account
in Antigravity before sending work to a second instance.

## Setup

The check built `crowbar-lever` and `crowbar-agent` with
`cargo build --locked -p crowbar-lever -p crowbar-agent --bins`. It used a
temporary home, workspace, XDG directories, Lever database and sockets.
The workspace contained only test files. A client on Lever's person socket
sent synthetic requests and inspected the thread record. Lever started
`agy acp --disable-telemetry --gemini-dir <folder>` for each instance.
The CLI handled authentication and every Model call. The client used no
provider API or API keys.

The signed-in runs used Bubblewrap and `xdg-dbus-proxy` to expose only
the desktop's Secret Service on the session bus. The signed-out runs
omitted that connection. The real home, project files and desktop were
outside the sandbox.

## Sign-in and sessions

- In two clean homes with the same Secret Service, `agy login --status`
  reported the same account. Without that service a clean home was signed
  out. The command reports CLI status and cannot identify the account for
  a particular Lever instance.
- Both instances reported `ready` (shown as **Installed**) in either
  case. Without access to the keyring, refreshing Models returned
  `Authentication required`, even in the folder used for a successful turn.
  Restoring access restored the Model list. Each instance offered eight
  Models and four modes.
- In a separate signed-out environment,
  `crowbar-agent login --harness <id>` started the CLI's browser sign-in
  and created settings only in the selected folder. The check stopped at
  the authorization link. The existing sign-in stayed in place.
- A thread in the first folder repeated a random phrase exactly. After a
  Lever restart it recalled that phrase without the question supplying it.
  The CLI's ACP `session/list` showed one session in that folder and none
  in the second. Pointing the same instance at the second folder caused
  Lever to refuse continuation. Neither list changed. Restoring the first
  folder let the thread recall the phrase again.
- Switching the thread from `gemini-4-neon` at low effort to
  `gemini-4-carbon` at medium effort preserved the phrase and Ask first.
  Lever's record showed the new Model and effort after another restart.

## Permissions and Stop

Each check compared the request and act in Lever's record with the file
contents or the tool result.

| Check | Observed result |
| --- | --- |
| Ask first, refuse an edit | The request showed the file and proposed change. The file kept its original contents. |
| Ask first, refuse a command | The request showed the command. It created no file. |
| Allow once | A local `printf` wrote a marker. Repeating the same command asked again. Refusal left the reset file unchanged. |
| Lever's MCP bridge | The CLI presented `MCP Tool list_waits` as a command request. Allowing it once returned `{"waits":[]}` in the recorded act. |
| Stop during a command request | The request became withdrawn and the turn stopped. The file stayed absent. The next turn in the same thread answered normally. |
| Stop during a running command | A command wrote a marker and waited 12 seconds before its next write. Stopping it after the first write ended the turn. The second marker was absent after 14 seconds and after the next successful turn. |
| Accept edits | A file edit went through without a request. A shell command asked and, on refusal, created no file. |
| Plan | The Model answered an edit request without using a tool or changing the file. |
| Auto | A local `printf` wrote a file without asking. |

For the refused actions the CLI ended the turn with no answer text. Lever
recorded the turn as `done` and the refused act as `failed`. Use the act and
the request to tell what ran.

## Limits

These observations cover one existing sign-in and specific actions. They
do not establish isolation between accounts, a complete browser sign-in,
an OS restriction on Plan, or a general rule for which commands Auto
allows. Native Swarm child events and cancellation, the graphical interface
and installation were outside this run.

See the [initial ACP checks](antigravity-acp-2026-12-11.md) and
[Lever's setup guide](../../lever/README.md#harness-instances-and-settings-file).
