# Stop and archive after the idle harness has gone

On December 30, 2026, release build `bb8df2a7b7` ran the
[cleanup fixture](lever-harness-cleanup-2026-12-30.md) for
[#1941](https://github.com/crowbaros/crowbaros/issues/1941).
Each run used 20 scripted harnesses in isolated, unprivileged namespaces
with throwaway state. The fixture checked control group placement and
ran the process-group fallback separately. No live account or inference
service was used.

## Commands that keep running

Each of five idle harnesses left a command in its original process group.
With task child lists hidden, the fixture paused Lever after its scan
during each archive on fallback. Each command then forked a child that
started a new session. In [build `a0b7b626bb`](lever-cleanup-process-groups-2026-12-30.md)
all five children survived. In `bb8df2a7b7` Lever ended and reaped all five
within a second of the last archive. With control groups the children
started their sessions before archive and both builds cleared them.

In separate runs five working harnesses crashed. Each had a command
whose main thread had ended while another thread ran. Linux reported
`Z` for the leader. On fallback all five workers survived in `a0b7b626bb`
and none survived in `bb8df2a7b7`. Control groups cleared all five in both
builds. All 128 unrelated children kept running in these tests.

The fixture also returned `EPERM` on direct stop and kill signals to
the five idle commands on fallback. The five Stop replies took
205.406 to 206.653 ms in `a0b7b626bb` and 3.665 to 4.603 ms in
`bb8df2a7b7`. Lever tried `SIGSTOP` once and `SIGKILL` six times per command.
The fixture ended the commands after the retries. A refused signal
does not reproduce an uninterruptible disk wait.

## Process reads and disk waits

Across 38 runs the service thread scanned the top of `/proc` once in
2,097 of 6,171 complete passes between polls and skipped it in the other
4,074. Workers can read processes independently.

The counts cover the first complete service pass after five harnesses
crashed with 534 processes present. The
[counting method](lever-cleanup-process-groups-2026-12-30.md) includes
reads returning no data. Separate runs timed Stop on the person socket
in milliseconds, one run per mode for each timing. The last two columns
show a 250 ms wait during session file removal and another during a
SQLite checkpoint. Both operations ran on workers. All four replies
arrived during the waits.

| Tracking | Process file opens | Reads | Stop during crashes | Stop during removal | Stop during checkpoint |
| --- | ---: | ---: | ---: | ---: | ---: |
| Control groups | 655 | 3,580 | 33.544 | 1.767 | 1.188 |
| Fallback | 725 | 3,804 | 20.156 | 5.323 | 5.710 |

The [service regressions](../../lever/src/service/slots/tests/cleanup.rs)
also check a bridge exiting before a new harness launches, failed
placement at launch and delivery of exit codes to the right thread.
The socket timings do not measure the drawer or the original disk load.
Control group teardown can still wait for the group to empty.
