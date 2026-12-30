# Late forks and shutdown during harness cleanup

On December 30, 2026, release builds of Lever at `fb79d830ec` and
`2c6045395d` ran the [scripted cleanup fixture](lever-harness-cleanup-2026-12-30.md)
for [#1941](https://github.com/crowbaros/crowbaros/issues/1941).
The fixture used 20 synthetic harnesses in private user, process and
network namespaces. It checked placement in delegated control groups
and ran separately with the POSIX process-group fallback.

## When Linux has no task child lists

The fixture returned `ENOENT` on opens of task `children` files. Five
working harnesses each left a helper running when they crashed. Another
thread had 128 unrelated children that Lever had adopted.

In one run, the helpers waited on pipes. Once Lever had read the process
table, the fixture paused the service thread, let each helper fork a
child and checked that the child was in the intended process group.
It then let cleanup continue. There were 534 processes before the forks.

- At `fb79d830ec`, all five children were still running after one second
  on fallback. Control groups ended all five.
- At `2c6045395d`, all five had ended and been reaped within one second
  in both modes. All 128 unrelated children stayed alive. When the
  kernel still reported the original group, Lever scheduled another
  check with a fresh process table.

In another run the helpers forked **before** the scan, for 539 processes.
The fixture paused Lever at its next call to `poll` and read the state
of the five children. At `fb79d830ec` all five were zombies in the fallback
run. They were reaped on a later pass. At `2c6045395d` all five had been
reaped by the end of the first pass in both modes. Lever asks the kernel
which recorded descendants it can reap, including those whose parent
changed after the scan.

The table counts service-thread opens under `/proc` in the first crash
pass at `2c6045395d`. The first two rows repeat the earlier workload
with five helpers and 128 unrelated children. Each case ran once per
mode. Each pass scanned the top of `/proc` once.

| Workload | Control groups | Fallback |
| --- | ---: | ---: |
| Task child lists available | 851 | 881 |
| Task child lists unavailable | 950 | 1,047 |
| Lists unavailable, five children forked after the scan | 1,028 | 1,045 |
| Lists unavailable, five children forked before the scan | 1,067 | 1,186 |

## Waiting for file removal before releasing the state lock

With the `rustix/use-libc` build, the fixture delayed the first session
file removal during shutdown by 1.5 seconds. It checked the running
marker and tried to take the state lock 950 ms into the delay.
All 20 files were still present. At `fb79d830ec` on fallback the marker
was gone and the lock was free. At `2c6045395d` the marker remained
and Lever held the lock in both modes. The worker removed all 20 files
before Lever exited successfully.

Across these ten runs at `2c6045395d`, the service thread made one full
scan in 259 of 1,469 complete intervals between calls to `poll` and none
in the other 1,210.

## A write can still wait for the log header

In the four runs with children forked before or after the scan at
`2c6045395d`, the fixture sent a new message after the checkpoint
worker finished syncing the main database. In all four runs SQLite
wrote a new 32-byte header to the write-ahead log and synced it on the
service thread. That sync took 4.45 to 5.47 ms. The earlier injected
wait on a checkpoint page write did not exercise this sync.
