# Recovering an Antigravity thread after an authentication error

On December 12, 2026 UTC, an Antigravity thread whose first turn failed
for lack of authentication answered its next message after the CLI could
reach an existing sign-in. Lever stayed running throughout each check.

## Setup

The checks used an added instance with Antigravity CLI 1.5.28 and the
built-in instance with CLI 1.5.29 installed through
[Lever Settings](antigravity-install-2026-12-12.md). Each ran in a
temporary home with a separate project, settings folder, Lever database
and sockets. Lever launched Google's `agy acp` with `--disable-telemetry`
and the instance's `--gemini-dir`. The CLI handled every Model call.

The desktop's session bus was unavailable at first. A filtered proxy
then made just the desktop's Secret Service available to the CLI, as in
the [signed-in checks](antigravity-authenticated-2026-12-12.md).

## Results

- With no sign-in available, CLI 1.5.28 answered a direct `session/new`
  request with code `-32000` and message `Authentication required`.
- With both CLI versions, refreshing Models returned `harness-error`.
  The error and the failed first turn named the instance in
  `crowbar-agent login --harness <id>`. The terminal client's `models`,
  `modes` and `efforts` commands each exited with status 1 and gave the
  same guidance.
- A displayless driver using the Settings state and live backend with
  CLI 1.5.29 showed **Installed**, an empty Model list and **Sign in**.
  Choosing **Refresh** gave the command for the built-in instance.
  The terminal login reached the browser authorization link. The check
  stopped there.
- After restoring access to the existing sign-in, the instance check
  and Model refresh returned eight Models and four modes for each CLI
  version. Settings listed the eight Models for 1.5.29. Neither instance
  reported an account name. The next message on each original thread
  asked for a new random phrase and received it exactly.

The check did not complete a new browser login, switch accounts, test
isolation between accounts or draw the Settings window.
