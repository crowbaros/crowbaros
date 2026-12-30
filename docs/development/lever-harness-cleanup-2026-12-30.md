# Answering Stop while harnesses end

On December 30, 2026, release builds of Lever at `06ff11fb40` and
`fb79d830ec` served the same scripted requests for
[#1941](https://github.com/crowbaros/crowbaros/issues/1941).
Each run used unprivileged user, PID and network namespaces, a private
`/proc` mount and throwaway home, state and runtime directories. Lever
and the [scripted Claude Code harness](../../lever/examples/crowbar-stub-claude.rs)
were built with `--release`. The harness used no real account or inference
service. Trace output stayed outside watched directories.

## One cleanup pass

Twenty threads each had a running harness. With the driver, Lever and
512 sleepers there were 534 processes at the start. The fixture checked
each harness's placement in `/proc`. All 20 had their own thread control
groups under a delegated cgroup v2 subtree in one set of runs. None did
in the other set, which used the POSIX process-group fallback.

The fixture paused ten idle harnesses, let Lever close their input at
a four-second idle timeout and released them together to exit. It then
sent `SIGKILL` to five working harnesses. In another run each of those
five left a child running. A further run gave Lever 128 adopted children
from a different thread. All these children counted toward the 512
sleepers. Cleanup ended the five children left by the dead harnesses.
All 128 unrelated children kept running.

The fixture held the service thread as `poll` returned, queued Stop for
another working thread on an open person socket and released the service
thread. The pass ran until Lever called `poll` again. Stop time ran from
sending the request through reading its successful reply.

Each pair shows the median of three runs per revision, earlier → later.
The fixture alternated revisions for each case.
A library loaded in Lever alone timed the calls with a monotonic clock.
Scans count enumerations of the top of `/proc`. Opens count each `open` or
`open64` attempt on a file under `/proc` by the service thread during the
pass, including process status, task child lists and orphan details.

| Process tracking | Harnesses ending | Scans | Opens | Pass (ms) | Stop (ms) |
| --- | --- | ---: | ---: | ---: | ---: |
| Control groups | 10 idle | 0 → 0 | 91 → 60 | 0.994 → 0.883 | 2.419 → 2.410 |
| Control groups | 5 killed | 10 → 1 | 5,376 → 679 | 35.265 → 17.009 | 36.487 → 18.263 |
| Control groups | 5 killed, 5 children | 15 → 1 | 8,079 → 912 | 49.523 → 27.152 | 50.827 → 28.374 |
| Control groups | 5 killed, 5 children, 128 unrelated | 15 → 1 | 14,599 → 838 | 68.608 → 24.289 | 72.192 → 25.668 |
| Fallback | 10 idle | 10 → 0 | 5,341 → 63 | 22.784 → 0.634 | 26.239 → 5.473 |
| Fallback | 5 killed | 15 → 1 | 7,986 → 679 | 43.154 → 15.906 | 46.404 → 20.268 |
| Fallback | 5 killed, 5 children | 20 → 1 | 10,676 → 960 | 61.122 → 25.908 | 64.355 → 29.330 |
| Fallback | 5 killed, 5 children, 128 unrelated | 20 → 1 | 17,194 → 878 | 76.690 → 24.011 | 83.224 → 27.756 |

With control groups, Stop already took about 2.4 ms when the ten idle
harnesses ended. The largest waits came when working harnesses crashed.
Across 24 runs at `06ff11fb40`, the service thread scanned more than
once in 515 of 2,831 complete intervals between polls. Across the same 24
runs at `fb79d830ec`, it scanned once in 554 of 3,481 intervals and
skipped the scan in the rest. Other workers can inspect processes
independently. None opened a process file during the passes in this table.

One extra run per revision in each mode simulated a kernel without task
child lists by returning `ENOENT` when Lever opened a task's `children`
file. With the 128 adopted children, the five crashes took 32 scans with
control groups and 37 on fallback at `06ff11fb40`, and one in each mode
at `fb79d830ec`. This checked children already present at the scan. It
did not cover a later fork without these files.

## Waiting on the disk

With the 128 adopted children still running, a separate connection to the
throwaway database wrote a 5,000,000-byte value to a table of its own with
automatic checkpoints off. Lever's next commit crossed SQLite's usual
1,000-page threshold. The fixture sent Stop after the write-ahead log
sync and before the main database sync finished. Checkpoint time includes
both syncs. Writes count calls to write pages back into the main database.

| Process tracking | Writes | Checkpoint (ms) | Stop (ms) |
| --- | ---: | ---: | ---: |
| Control groups | 1,481 → 1,495 | 15.131 → 27.269 | 40.519 → 6.150 |
| Fallback | 1,481 → 1,495 | 15.975 → 27.104 | 31.950 → 7.135 |

The worker wrote more pages and took longer. Lever answered all six
requests before the worker finished the main database sync. On the
earlier revision every reply came after that sync. The twelve runs per
revision without the 128 adopted children gave the same ordering.

Separate release builds with `rustix/use-libc` let the library time the
descriptor-relative removal of each session's MCP file. Across 90 removals
per revision without a delay, the median time in `unlinkat` was
14.3 → 13.3 μs. No removal took more than 66 μs.

To isolate the effect of waiting on the disk, another set of runs held
the first file removal for 250 ms and sent Stop during that wait. Later
in each run the fixture held the first checkpoint write for 250 ms and
sent another Stop. The tables above exclude these injected waits.

| Process tracking | Stop during file removal (ms) | Stop during checkpoint (ms) |
| --- | ---: | ---: |
| Control groups | 252.818 → 1.823 | 289.309 → 1.374 |
| Fallback | 255.745 → 4.778 | 278.344 → 7.682 |

At `06ff11fb40` both operations ran on the service thread and every
reply came after the wait. At `fb79d830ec` all twelve replies arrived
while the workers were still waiting. In one more run per mode, the first
removal during shutdown waited 1.5 seconds. All 20 files were gone when
Lever exited successfully.

These socket measurements separate waiting for a file operation from
the time that operation takes. The injected waits do not recreate the
original disk load or predict how long the drawer takes to update.
Writing a transaction can still wait for storage. If file removal cannot
be queued, Lever removes the file itself.

## Regression checks

On the original code the [departure and exit checks](../../lever/src/service/slots.rs)
counted 15 and 20 scans in one pass. The [file removal check](../../lever/src/claude/transport.rs)
saw the calling thread unlink the file. The [large commit check](../../lever/src/store/tests.rs)
found 1,487 pages already checkpointed on return from the write.

On the measured revision the [late fork check](../../lever/src/sys/tests.rs)
found a child born after the scan. Stopping that harness left a sibling
alone, and the next pass took a fresh snapshot. The file check saw the
worker remove the file after both a stop and a forced exit. The database
check waited for the worker to finish and reopened the full value.
All Lever checks passed.
