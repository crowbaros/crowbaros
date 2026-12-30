# Which processes Lever stops during cleanup

On December 30, 2026, release build `a0b7b626bb` ran the
[scripted cleanup fixture](lever-harness-cleanup-2026-12-30.md) for
[#1941](https://github.com/crowbaros/crowbaros/issues/1941).
Each run started 20 synthetic harnesses. The fixture checked
placement in delegated control groups and ran separately with the
POSIX process-group fallback. It used unprivileged user, process
and network namespaces, a private `/proc` mount and throwaway state.
It used no live account or inference service.

## Process reads

Five working harnesses crashed while each had one child. Lever had
adopted 128 unrelated children from another harness. There were 534
processes at the start. The table covers the first complete pass from
`poll` returning to the next call to `poll` on the service thread.
Separate runs counted `open` and `open64` attempts on files under
`/proc`, and `read`, `readv`, `pread` and `pread64` calls on those
files. A library loaded in Lever counted calls through libc, including
reads that returned no data. These runs supplied no times.

| Tracking | Revision | Scans | Opens | Reads | Reads returning data | Bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Control groups | `06ff11fb40` | 15 | 14,599 | 73,760 | 59,171 | 3,295,373 |
| Control groups | `a0b7b626bb` | 1 | 735 | 3,743 | 3,009 | 180,272 |
| Fallback | `06ff11fb40` | 20 | 17,193 | 89,284 | 72,106 | 4,003,626 |
| Fallback | `a0b7b626bb` | 1 | 805 | 3,972 | 3,168 | 190,065 |

Across 33 runs at `a0b7b626bb`, the fixture recorded 5,182 complete
passes. The service thread scanned the top of `/proc` once in 1,576
and skipped it in the other 3,606. Workers can inspect processes
independently.

## Stop on the person socket

In separate runs with no injected disk waits, the fixture queued
Stop for another working thread while ten idle harnesses ended
together and again during the five crashes above. Later it asked for
another Stop after the worker synced the write-ahead log. The table shows
one run per mode at `a0b7b626bb`, in milliseconds. Both checkpoint
replies arrived before the worker finished syncing the main database.

| Tracking | Stop during idle exits | Crash pass | Stop during crashes | Checkpoint | Stop during checkpoint |
| --- | ---: | ---: | ---: | ---: | ---: |
| Control groups | 2.434 | 19.300 | 20.808 | 25.663 | 1.227 |
| Fallback | 5.748 | 17.626 | 21.645 | 25.060 | 4.314 |

## Late children and new harnesses

The fixture hid Linux's task child lists and let five helpers fork
after Lever had scanned the process table. It tried three cases. The
new children stayed in their group, started their own group with
`setpgid`, or set a process name containing an invalid UTF-8 byte.
At `a5651dac39`, all five children survived on fallback when they
changed group, and all five survived with invalid UTF-8 in their
names. At `a0b7b626bb`, all five ended and were reaped within one
second in each case and tracking mode. The 128 unrelated children
kept running. Shutdown with five pending fallback kills left no
child or zombie, whether the children stayed in their original group
or started a new one.

When helpers forked **before** the scan, control groups cleared all
five children during the first pass. On fallback the fixture paused
Lever at the next `poll`. All five helpers and their five children
were stopped, each child still linked to its parent. The fresh scan
can then find a late child even if its group changed. All five
children were reaped within one second after the pause.

Five idle harnesses each forked on exit. In both modes the commands
survived until Stop or archive, which ended and reaped all five.
In separate runs the children took the name of Lever's MCP bridge
and the fixture opened new turns on the same threads. At `a5651dac39`,
Stop killed all five new harnesses in each mode after the bridges
exited. At `a0b7b626bb` all five replacements kept running in both
modes, whether the bridges exited before or after the new turns
started or were still running at Stop.

Separate [service checks](../../lever/src/service/slots.rs) cover
a probe that exits with a partial line while a child holds its pipe
open, the shared teardown for title and image harnesses, and a
project action in its own control group. The probe's diagnostic
was available while its child awaited cleanup.

## A child that cannot be signalled

The fixture returned `EPERM` on direct `SIGSTOP` and `SIGKILL` calls
to five late children and left `cgroup.kill` working. The socket request
asked another thread to stop. Each pair shows one run per revision,
`a5651dac39` → `a0b7b626bb`. The last column includes later cleanup
passes while the fixture kept denying the signals on fallback.

| Tracking | Task child lists | Stop (ms) | Longest cleanup pass (ms) |
| --- | --- | ---: | ---: |
| Control groups | available | 6,206.790 → 28.138 | 6,205.289 → 26.749 |
| Fallback | available | 8,198.914 → 37.180 | 8,194.176 → 30.408 |
| Fallback | hidden | 31.223 → 26.544 | 1,006.794 → 21.522 |

The control groups ended all five children. On fallback at
`a0b7b626bb`, Lever tried to stop each child once. When the 200 ms
deadline passed, it tried to kill each child and retried five times
with increasing delays. The fixture counted the attempts for three
seconds after the first kill signal and then ended the five children
itself. A denied signal does not reproduce an uninterruptible disk
wait.

## Disk waits

The `rustix/use-libc` release build let the fixture delay a session
file removal and a checkpoint write separately by 250 ms. Stop took
1.707 and 1.370 ms respectively with control groups, and
6.462 and 4.509 ms on fallback. All four replies arrived during
the wait. With the first removal delayed 1.5 seconds at shutdown,
Lever still held the state lock and kept the running marker 950 ms
into the wait. All 20 files were removed before exit in each mode.

SQLite can still sync a new log header on the service thread. A full
file removal queue makes Lever remove the file itself. These socket
measurements do not predict drawer latency or recreate the original
disk load.
