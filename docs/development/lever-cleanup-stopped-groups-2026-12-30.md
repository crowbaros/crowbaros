# Stop after a command leaves a replacement in its group

On December 30, 2026, the [cleanup fixture](lever-harness-cleanup-2026-12-30.md)
ran release builds `bb8df2a7b7` and `c70c45c4a9` for
[#1941](https://github.com/crowbaros/crowbaros/issues/1941). In isolated,
unprivileged namespaces it started 20 scripted harnesses and checked
which reached a control group. The replacement and ordinary timing
runs had 534 processes. The fixture used temporary state and no live
accounts or inference.

## Stop and Stop All

Five idle harnesses each left a command in their process group. With
Linux task child lists hidden, the fixture paused Lever after the
service thread scanned the process table on fallback. Each command
started a child in the same group, then exited. The fixture checked
that Lever had adopted the child before letting the request proceed.

In [build `bb8df2a7b7`](lever-cleanup-retired-commands-2026-12-30.md) all
five children survived individual Stops on fallback. In a separate run,
Stop All omitted all five threads and the five children survived.
In `c70c45c4a9`, Lever ended all five children in each run and reaped
them within a second of the final reply. Stop All listed all five threads.
The 128 children of an unrelated harness kept running through the
individual Stops.

With control groups the fixture held Lever before dispatch and
checked the same replacements. Both builds ended and reaped all five
children in both runs. Stop All listed all five threads. One baseline
Stop All observation was repeated after a process disappeared between
opening and reading its status file. The fixture treated the kernel's
`ESRCH` as a vanished process on the repeat.

The [service checks](../../lever/src/service/slots/tests/cleanup.rs)
also replace a command a second time during the follow-up scan and
check that a closing helper and a new harness survive. They verify
sender classification while a command is held, after refused signals
and for a held child in another session. When a fallback harness and
two adopted commands exit together, a wait for each command by process
ID returns its exit code of 17. These tests do not cover an exit in a
control group that Linux has already removed.

When the fixture returned `EPERM` on direct signals to five idle
commands on fallback, the five Stop replies took 3.707 to 4.497 ms.
Each command received one stop attempt and six kill attempts. The
fixture ended the commands after the final retry. This checks signal
refusal and does not simulate a task in an uninterruptible sleep.

## Service passes and disk waits

Across 42 runs of `c70c45c4a9` the service thread scanned the top of
`/proc` once in 2,388 of 6,785 complete passes between polls. It
skipped that scan in the other 4,397. Workers can scan independently.

The [process counts](lever-cleanup-process-groups-2026-12-30.md)
include reads returning no data. In the first complete service pass
after ten idle harnesses exited, Lever made 104 reads and no full scan
in either mode. On `06ff11fb40` the same pass took 10,942 reads with
control groups and 42,378 on fallback.

The table covers the first complete service pass after five working
harnesses crashed. With the same workload on `06ff11fb40`, Lever made
73,760 reads with control groups and 89,284 on fallback. Separate runs
timed Stop on the person socket in milliseconds. Each of the last two
columns shows Stop during a 250 ms wait on a worker. All four replies
arrived during the waits.

| Tracking | Process file opens | Reads | Stop during crashes | Stop during removal | Stop during checkpoint |
| --- | ---: | ---: | ---: | ---: | ---: |
| Control groups | 651 | 3,528 | 37.070 | 1.815 | 4.774 |
| Fallback | 774 | 3,847 | 21.719 | 5.706 | 4.322 |

The socket timings measure one request per case and mode. They do not
measure the drawer or reproduce the original disk load. Control group
teardown can still wait, as can SQLite log header syncs and session
file removal when the worker queue is full.
