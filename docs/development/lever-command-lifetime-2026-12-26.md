# A command after its turn ends

On December 26, 2026, Codex CLI 0.179.0 ran through Lever at
`a2c6e7578e`. Lever started the installed app-server with a private Codex
home, a throwaway project and a [scripted local Model](../../lever/tests/suite/codex/responses_stub.py).
Only loopback was used for the Model. The run used no account and no
inference service. Lever used its process-group fallback.

## What happened

The Model called `exec_command` with `python3 probe.py`, a yield of 500 ms
and no login shell. The script listened on a loopback port the kernel
chose, printed “Ready” and was to leave a marker after 160 seconds. The
Model finished its answer while the command ran. The drawer was closed.

At the end of the turn and 116 seconds later the process was alive and a
TCP connection succeeded. Lever logged an idle stop at 120 seconds. At
124 seconds the process was gone, the connection was refused and the
marker was missing. Resuming the thread then gave the terminal the same
line it had shown while the server ran.

```text
[act] /usr/bin/bash -c 'python3 probe.py' (working)
```

The surface socket still gave the drawer a finished turn with a
`working` act, with no explanation of the end. This check read the
socket and the terminal. It did not open a graphical desktop.

## Regression checks

The [two-minute check](../../lever/tests/suite/codex/running_commands.rs)
uses the same call and a marker to release the listener early with exit
code 7. On the affected code it failed at 124 seconds with the listener
gone and the act still `working`. With command tracking, it could connect
at 124 seconds. The act was in the background. Releasing the command
updated that same act to failed with exit code 7.

In another run on `9ba5af8244`, the listener had a fixed lifetime of 128
seconds. It accepted a connection 124 seconds after the turn. Resuming
then showed the command and the port, both marked `background` with
`crowbar-agent --stop ID` beside them. After the listener wrote its marker,
the terminal showed “Ended with exit code 0.” Lever stopped the thread's
harness two idle minutes later.

A second check leaves a command running **without a socket** for at
least three seconds with a 1.5-second idle limit. Codex CLI 0.179.0,
Claude Code 2.1.354 and OpenCode 2.6.4 each kept it alive, reported exit
code 7 on its original act and retired after it ended. Claude Code ran
`Bash` with `run_in_background`. OpenCode ran `shell` with `background`.
Both used the [scripted local Model for their protocols](../../lever/tests/suite/codex/model_stub.py).
With a three-second limit and the same harnesses, running
`crowbar-agent --stop ID` ended a 40-second command early in each case,
both with and without the listener. At the check one second later, the
process was gone and the terminal said “Stopped.”

## Time in the drawer

Two other Codex runs used the default idle time and a single command,
`printf ready`, that finished before the answer. At the end of the turn a
surface client sent `{"op":"drawer-thread","thread":"ID"}` with the ID
Lever returned for the thread. The client kept that connection open.

- With no further requests, Lever still had the harness at 476 seconds
  and logged its idle stop at 480 seconds.
- With the drawer showing the thread for 124 seconds, Lever still had
  the harness. The client sent `{"op":"drawer-thread","thread":null}`.
  Lever had stopped the harness by the next check 0.1 seconds later.

The [slot check](../../lever/src/service/slots.rs) also switches threads,
disconnects one of two drawer clients and checks that the view never
resets the clock. Headless drawer checks at 360 and 1024 pixels covered
a late listener and a helper's command, the Stop control and an earlier
turn's result. They used scripted events.

## Work left behind

With a delegated Linux control group, a scripted ACP harness launched a
loopback listener in a new session and another child. Lever showed the
port on the launching turn. Stop removed both processes and their thread
group. The [control group checks](../../lever/tests/suite/thread_processes.rs)
also kept a second thread alive during archive and ended its processes
when its harness crashed. A separate Codex fixture acknowledged Stop and
left a child running. With the cleanup in `722490609`, the child ended
with the group.

The Antigravity ACP fixture also launched a command that left a child
without a socket. Lever showed the job and kept it until Stop. This used
the fixture only. The [earlier Antigravity check](antigravity-workers-2026-12-12.md)
found that the CLI waited for the command before ending its turn.

## To repeat

From the repository root, point the variables at installed executables.
Use the binaries directly, without a wrapper that signs in or provides
account settings. The tests supply their own settings and homes. CI
skips the checks that need installed harnesses.

```sh
CROWBAR_CODEX=/usr/bin/codex cargo test --locked -p crowbar-lever --test suite -- --ignored real_codex_keeps_a_command_past_the_idle_timeout
CROWBAR_CODEX=/usr/bin/codex CROWBAR_CLAUDE=/usr/bin/claude CROWBAR_OPENCODE=/usr/bin/opencode cargo test --locked -p crowbar-lever --test suite -- --ignored --test-threads=1 command_without_a_socket
```
