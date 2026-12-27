# Room for builds and a guest

On December 27, 2026 UTC I compared the [capacity
rules](../architecture.md#sharing-a-machine) in `333baa9e` and `f7accb47`.
Both ran the same Rust source and dependencies from `333baa9e`. I varied
the copy of [`base/capacity.py`](../../base/capacity.py) that admitted the work.

## Work

Each row ran in a fresh Linux control group with 12 processors by affinity
and quota, `memory.high` of 12 GiB, `memory.max` of 15.5 GiB and no swap.
An idle process held 768 MiB, leaving about 11.2 GiB available. For the
tight pair, `memory.high` was 7.5 GiB, leaving 6.7 GiB. The eight-processor
pair changed only the affinity and quota.

Each build had an empty target directory and shared the group's private
reservation directory. Requests started 75 ms apart. Each went through
`capacity.py run --kind build --wait 600`, recorded its start and
`CARGO_BUILD_JOBS`, then ran `cargo build --offline --locked -p` with
`crowbar-lever` or `crowbar-protocol`. The compiler was Rust 1.101.0.
Dependencies were downloaded in advance and there was no compiler cache.
In the five-job pair the first request specified `--jobs 5`. In the
two-job pair the first two requests specified `--jobs 2`. All other job
counts were automatic.

## Builds together

Elapsed time includes the queue, from the first request to the last exit.
CPU time is the group's `cpu.stat` usage. The peak is `memory.peak`,
including the idle allocation and file cache. Stalls are the increase in
`full total` in `memory.pressure`. For each run `some total` increased by
the same amount as `full total`.

| Requests | Rules | Jobs in order | Elapsed (s) | CPU (s) | Peak (GiB) | Stalls (ms) |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Two Lever builds | Before | 6, 6 | 163.11 | 544.55 | 4.52 | 2.475 |
| | After | 12, 12 | 121.52 | 511.69 | 6.86 | 0 |
| Three protocol builds | Before | 6, 6, 6 | 66.19 | 112.29 | 3.10 | 0 |
| | After | 12, 12, 12 | 59.20 | 97.09 | 3.14 | 0 |
| Three protocol builds, first given five jobs | Before | 5, 6, 6 | 56.20 | 90.04 | 2.97 | 0 |
| | After | 5, 4, 12 | 45.46 | 109.03 | 3.74 | 0 |
| Three protocol builds, first two given two jobs each | Before | 2, 2, 6 | 76.26 | 115.65 | 2.91 | 0 |
| | After | 2, 2, 2 | 31.78 | 129.66 | 5.00 | 0 |
| Two protocol builds, tight | Before | 1, 1 | 179.62 | 71.00 | 2.63 | 0 |
| | After | 6, 6 | 37.16 | 58.84 | 2.43 | 0 |
| Three protocol builds, eight processors | Before | 6, 6, 6 | 52.46 | 84.92 | 3.13 | 0 |
| | After | 8, 1, 8 | 38.49 | 93.00 | 3.36 | 0 |

Twelve jobs reserve 11 GiB. The next automatic build waited for that
reservation to end. With five jobs specified, the second build started at
20.21 s before and 0.21 s after. The two overlapped and finished by 23.70 s.
With two jobs specified for each of the first two builds, the third started
at 49.72 s before and 0.50 s after. All three ran together for over 30 s.
On eight processors the one-job build ran alongside the first build and
then the third. In the tight pair the two one-job starts came at 60.56 s
and 152.13 s. The six-job starts came at 0.12 s and 18.60 s.

Every measured build succeeded. There were no events at either
memory limit, no swap use and no out-of-memory kills. The Lever pair had a
higher total peak. Anonymous memory sampled every 50 ms peaked at 2.86 GiB
in both runs. File cache at the end was 2.64 GiB and 4.46 GiB respectively.
Each row is one observation on a shared host. Other work and file cache
varied, so these times do not predict a speedup on another run.

## A guest during a build

Two automatic protocol builds asked together. About a second into the
first, a third process called `capacity.reserve("guest")` for 4.5 GiB,
started QEMU under KVM with 4 GiB preallocated, and followed its process.
The guest booted a Linux kernel and a small initramfs with no disk or
network. Its first process reported on the serial port. This checks
admission and startup. It does not measure a Base boot.

| Rules | Build jobs | Guest wait (s) | Request to serial message (s) | Total (s) | Peak (GiB) | Stalls (ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Before | 6, 6 | 0.07 | 1.51 | 46.87 | 5.19 | 41.441 |
| After | 12, 6 | 17.43 | 19.16 | 37.47 | 5.53 | 0 |

The guest waited 17.43 s because the first build reserved 11 GiB. Its
checkout was free and no other guest had asked. Once the build returned
enough memory, the wait was bounded by one half-second poll plus scheduling
and the time to take the lock and read the machine. The first build ended at
18.21 s. The guest got its reservation at 18.63 s, about 0.42 s later.
The second build had asked before the guest and started at 19.10 s.
The length of a running build has no fixed upper bound.

## File cache

In a separate check with no builds, I kept a 96 MiB file mapped and 64 MiB
of shared memory resident while reading another 512 MiB. The group's
384 MiB `memory.high` caused the kernel to reclaim file cache. The 2 GiB
`memory.max` was never reached. Linux reported 1 MiB of active and 297 MiB
of inactive file pages. The two versions reported 297 MiB and 298 MiB
available. Freeing the shared memory raised the second reading to 363 MiB.

The [tests](../../base/test_capacity.py) also supply a larger active cache.
With 11 GiB available on the host, a group limit of 12 GiB, 1 GiB of
anonymous memory and 5 GiB of clean file cache, 4 GiB active, a lone build
gets all 12 processors both inside and outside the group.
