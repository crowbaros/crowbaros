# Lever project copies, 30 December 2026

[Issue #1995](https://github.com/crowbaros/crowbaros/issues/1995) asks three
questions. The memory left after many copies, the time spent waiting for
storage and the peak while comparing a single file have different causes.

I used release builds of `crowbar-lever`, starting at `06ff11fb40` on
`main`. I ran them on the same host in disposable, offline x86-64
guests with eight CPUs, 9 GiB of memory, glibc 2.44 and Linux 7.3.11.
Each boot had a fresh Btrfs volume on a raw virtio disk with the host
page cache bypassed, except where I booted the same disk again to check
recovery. I sent requests on the person socket. The harness was the
[Codex fixture](../../lever/tests/suite/codex_stub.py).
No Model ran.

## What Lever keeps after four copies

I repeated the [nine rounds of four copies](lever-delegate-copies-2026-12-26.md#open-files-and-memory).
I unpacked `git archive 1d931c13c7`, committed all 5,589 files (307.23 MiB)
in a new repository and ran `git -c pack.threads=4 repack -ad`. This
gives a reproducible tree, with a different pack and history from a
checkout of the project. That affects how much memory Git needs,
so I compared builds within this workload.

A parent in a copy gave three tasks in copies of its own. At the same time
the person asked for a copy of the project. I set `compare_with` to the
source commit on every request, saw four staging directories overlap and
kept all the copies until the end of round nine. I timed both requests
together, from sending them until both had replies. I waited for all
three tasks to finish and then two more seconds before reading memory at
rest. I sampled Lever's `/proc/<pid>/status` about every 10 ms through that
wait. Own memory is `RssAnon`. Total is `VmRSS`, including mapped Git
files and libraries. Neither includes the child processes. Peaks are
sample maxima and can miss short spikes.

In one boot I ran the base, then a build with all three changes.
This trial used `f8eed84f22` plus a flush of the state filesystem after
saving the copy record, as described below. Idle and peak show Lever’s
own memory in MiB.

| Round | Idle before | Idle after | Peak before | Peak after | Seconds before | Seconds after |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 312.9 | 221.5 | 313.3 | 221.6 | 11.54 | 12.00 |
| 2 | 460.3 | 225.5 | 460.3 | 225.5 | 11.68 | 11.84 |
| 3 | 590.2 | 225.5 | 590.2 | 225.7 | 11.82 | 12.07 |
| 4 | 590.8 | 226.4 | 590.9 | 226.4 | 12.07 | 11.98 |
| 5 | 592.5 | 229.5 | 592.5 | 229.6 | 12.62 | 12.06 |
| 6 | 595.0 | 227.0 | 595.1 | 229.7 | 13.30 | 12.15 |
| 7 | 595.8 | 227.1 | 595.9 | 227.2 | 12.02 | 12.45 |
| 8 | 597.6 | 227.2 | 597.6 | 227.3 | 12.24 | 12.56 |
| 9 | 599.2 | 230.3 | 599.2 | 230.4 | 11.90 | 12.42 |

After nine rounds the difference from the first was 8.8 MiB with
the changes and 286.3 MiB on the base. Peak total memory was
861.4 MiB before and 502.4 MiB after. I checked the 37 copies in
each run. The `HEAD`, `lever-base` and index trees matched the source
and `git status --porcelain` was empty.

Median seconds for the four copies, with the range in parentheses,
were 12.02 (11.54–13.30) before and 12.07 (11.84–12.56) after. Lever
used 38.81 (37.90–43.73) and 39.39 (38.78–39.44) CPU seconds respectively,
from the process's user and system times through both replies.
I saw up to 32 threads in both runs. The difference in elapsed time
is within the spread of these runs. Other workloads could see more
contention for the shared arena.

### Choosing the allocator setting

I first tried `malloc_trim(0)` when the last concurrent copy finished.
These are separate trials of `06ff11fb40` with each allocator change
alone. The trim trial and its control ran in that order in one boot.
One arena ran on a fresh boot. Times are medians and ranges.

| Trial | Idle after 1, MiB | Idle after 9, MiB | Peak own, MiB | Peak total, MiB | Seconds for four copies |
| --- | --- | --- | --- | --- | --- |
| Trim after copies | 254.3 | 342.0 | 479.8 | 637.3 | 12.07 (11.59–13.32) |
| Default | 255.9 | 591.0 | 596.2 | 858.0 | 13.43 (11.93–16.91) |
| One arena | 223.7 | 228.6 | 230.8 | 491.8 | 12.77 (12.01–14.60) |

Trimming helped but left a rise of 87.8 MiB from the first round to the
ninth. I also tried both changes together for three rounds. Idle memory
was 221.8, 225.2 and 225.3 MiB, close to the 223.7, 223.9 and 223.6 MiB
with one arena alone. Lever therefore limits the arenas alone.

[Service startup](../../lever/src/server.rs) calls
[`mallopt(M_ARENA_MAX, 1)`](../../lever/src/sys/process.rs) on glibc
before the workers start. Other C libraries keep their defaults. The
setting applies to the service process. It puts nothing in the
environment. In an isolated test process that already had two arenas,
four concurrent workers took the count to six with the call removed.
With the call, the count stayed at two. In the guest I also ran a
command through the harness and checked both processes' environments.
Neither contained `MALLOC_ARENA_MAX` or `GLIBC_TUNABLES`.

## Making 2,000 small files durable

I used the [#1845](https://github.com/crowbaros/crowbaros/issues/1845)
workload. For each number `n` from 0 to 1,999 I wrote the four bytes
`page` at `part-{n % 20}/page-{n}` in a plain folder. I started a fresh Lever,
flushed the guest filesystem and waited half a second before each run.
I timed `create-project-copy` through its reply and checked all 2,000
paths and their bytes in both folders, the counts, exclusions and list
of copies. On the busy volume a second writer cycled through a 64 MiB
file, writing 1 MiB, calling `fdatasync` and waiting 2 ms each time.
It finished at least 12 writes before the request. Idle means no such
writer. Other work on the host can affect both times.

I compared [#1888](https://github.com/crowbaros/crowbaros/pull/1888)
with its parent and three later builds. I tried each build once per
round, reversing the order of the builds in the middle round. The last
column counts completed writes by the other writer during each copy.

| Build | Idle seconds | Busy seconds | Concurrent writes |
| --- | --- | --- | --- |
| Parent of #1888, `529b05a03b` | 21.307, 21.683, 23.149 | 41.636, 42.118, 41.904 | 2018, 2013, 2019 |
| #1888, `07402dcb11` | 0.076, 0.066, 0.069 | 0.078, 0.074, 0.096 | 5, 5, 5 |
| Base, `06ff11fb40` | 0.360, 0.358, 0.337 | 0.572, 0.618, 0.601 | 30, 32, 31 |
| Before flushing the record, `f8eed84f22` | 0.365, 0.337, 0.354 | 0.602, 0.586, 0.602 | 31, 30, 30 |
| Also flushing the record | 0.357, 0.359, 0.361 | 0.648, 0.640, 0.614 | 32, 32, 31 |

The trial in the last row opened the state directory just after saving
the copy record. The worker in `4abdfa9359` opens the directory just
before saving and keeps the descriptor through the flush.
The trial added 5 ms to the idle median and 38 ms to the busy median.
Even on busy storage every copy finished and had the right contents.
#1888 removed the wait per file and changed other parts of copying too.
Later builds do more work, including writes to the recovery database.
These timings measure the whole operation. They do not isolate one
system call or predict a worst case.

### What can survive an interruption

I killed QEMU without shutting down the guest, booted the same disk,
and checked all 2,000 files before restarting Lever. This loses the guest's
memory, including its dirty pages. The host and disk stayed up. It tests
crash recovery on this storage, with no claim about a physical drive
losing power or ignoring a flush.

The complete tree survived all four cuts on `f8eed84f22`, but after
a successful reply the copy was missing from the list. I repeated that
cut and read a snapshot of the SQLite database and WAL before starting
Lever. The integrity check passed. It held the project and zero copies.
A retry with the same key made a second copy. The same loss of the
record was visible after a cut just before the final rename.

The main database uses a write-ahead log (WAL) with `synchronous=NORMAL`.
Syncing a directory does not flush the new transaction inside the WAL.
The worker therefore waits for a second `syncfs` on the filesystem holding
Lever's state. This keeps both waits off the service loop and covers the
case where the copies directory is a separate mount. Either wait can
include unrelated writers. The first protects the contents. The second
protects the record.

1. [Preparation](../../lever/src/project/copies.rs) finishes the files, Git
   data and directories under `.copying-<id>`, then flushes the staging
   filesystem, including data, metadata and any shared extents. Before
   this succeeds there is no recoverable or published name.
2. [The worker](../../lever/src/project/copies/stage.rs) renames the
   complete tree to `.preparing-<id>` and syncs its parent. Lever records
   the folder identity and request. The worker flushes the state
   filesystem before it can publish.
3. The worker checks the source, syncs the prepared directory, verifies
   its identity and checks cancellation and the deadline just before
   renaming it. Both renames stay in the same directory and refuse to
   replace an existing entry.
4. Lever attempts another parent sync after publication. An error here
   leaves the visible copy intact. A crash can leave the complete tree
   under its prepared name. A retry with a record checks the identity,
   source and Git branch before publishing it.

These steps assume a local filesystem with atomic rename and storage
that honors flushes. They cover initial publication. Later edits and
subsequent database changes have their own durability rules.

| Point of interruption | Name on reboot | Result on restart or retry |
| --- | --- | --- |
| First flush finished, before its return | `.copying-` | Startup cleared it. The key made a fresh copy. |
| Prepared name synced, before saving | `.preparing-` | No record. Lever kept the folder. The key made a fresh copy. |
| Record flushed, before the final rename | `.preparing-` | One record. The same key published the same ID. |
| Immediately after the successful reply | Final | One record. The same key returned the same ID. |

The first two cuts used `f8eed84f22`. The last two used the trial with
the second flush. For both of those I checked the project and the copy
count in the database before the restart.

### Stop and the two-minute limit

I used `strace -f -yy --seccomp-bpf` to identify the worker and its
directory descriptors. I delayed syscall exit, after the kernel did
the work, and checked that the worker was stopped there. This holds
the worker at the point where it cannot yet see a Stop or timeout.
It does not simulate a failing drive. I separately injected `EIO` at
the first and second `syncfs`. Each time Lever reported the error, left
no copy or record and accepted the same key after restart.

With `syncfs:delay_exit=6s:when=1` I sent `cancel-project-copy` on a
second connection. Measured from the start of the hold, the acknowledgment
came after 2 ms and the original request got `cancelled` after 6.009 s.
The stage was gone at 6.011 s. On the base these were 2 ms, 6.012 s
and 6.013 s. In another run I killed Lever at the same point with
SIGKILL. Its next start removed the hidden folder. In both cases I made
a complete copy with the same key after restart. Killing only the service
left the guest and its page cache running.

I delayed the same flush for 125 s. The request got the two-minute
error at 120.102 s from submission, while the worker still held its
slot and the hidden folder. It cleaned up 125.012 s after entering
the delay. No copy was published, the list stayed empty and a retry
after restart succeeded. These Stop, kill and timeout checks used
`f8eed84f22`.

I also held the worker for 125 s at the last directory `fsync`, with
a record already saved. Both builds warned at about 120.1 s that the
save was taking longer than expected. On the base the worker then
published the copy at about 126.1 s. On `f8eed84f22` the trace showed
the prepared folder being set aside for deletion at about 126.1 s.
There was no final rename, no copy in the list and no record on
restart. Retrying the same key succeeded.

Lever can answer a request at its deadline while the worker is still
in the kernel. There is no fixed bound on when the worker can clean
up and release its slot. Lever checks before and after each filesystem
flush and before the final rename. It cannot interrupt a rename already
in progress or retract a copy that has become visible. An explicit Stop
is refused once Lever has saved a person's copy for publication.

## Comparing a tracked file with a sensitive name

I committed one synthetic `.env` with 67,043,329 bytes. The working file
with CRLF was 67,044,352 bytes, just below 64 MiB. It consisted of 1,023
repetitions of NUL, `0xff`, 65,533 copies of `x` and CRLF, followed by a
lone CR. The commit used LF in place of each CRLF. The edited case replaced
the final CR in the working file with `!`. Each row started a fresh Lever
and requested one or four simultaneous current copies. I sampled about
every millisecond through the replies and again one second later.

Here are peak and idle `RssAnon` in MiB for the base and `f8eed84f22`.
An unchanged index was the control. Rewriting the same bytes invalidated
the index shortcut so the exact comparison had to read the file too.

| Working file | Copies | Before peak | Before idle | After peak | After idle |
| --- | --- | --- | --- | --- | --- |
| Index match | 1 | 67.9 | 4.0 | 67.7 | 3.4 |
| Index match | 4 | 261.7 | 5.7 | 261.5 | 3.4 |
| Exact rewrite | 1 | 131.9 | 4.2 | 67.8 | 3.4 |
| Exact rewrite | 4 | 401.7 | 6.6 | 261.5 | 4.7 |
| CRLF | 1 | 131.9 | 4.2 | 67.7 | 3.4 |
| CRLF | 4 | 518.0 | 6.6 | 261.5 | 3.5 |
| Last byte changed | 1 | 131.9 | 4.2 | 67.7 | 3.3 |
| Last byte changed | 4 | 518.0 | 6.6 | 261.5 | 4.7 |

Four staging folders overlapped in every four-copy case. Their largest
buffers need not overlap for the whole comparison. To separate this
saving from the allocator change I also ran a build of `06ff11fb40`
with just the bounded comparison. The CRLF and edited cases peaked
at 67.9 MiB or less for one and 261.8 MiB or less for four. The index
control still peaked at 67.9 and 261.7 MiB.

The working data added about 64 MiB per worker at peak on the base.
[The comparison](../../lever/src/project/copies/files.rs)
needs at most 64 KiB per worker in addition to Git's committed
blob. The peak still includes that blob. Only the changed case reported
`sensitive-edit`. Every copy had exactly the committed bytes and the
committed blob ID in its index.

For working bytes W and committed bytes C the property is
`W == C || remove_cr_before_lf(W) == C`. Removing a CR always shortens
the input, so equal lengths require an exact match. A CR at a read
boundary waits for the next byte. I ran the property test with 2,048
generated cases on `4abdfa9359`. It checks exact and normalized copies,
one-byte edits and unrelated binary data across short reads. Other checks
cover mixed endings, a final CR, empty files, truncation, growth, I/O
failures, cancellation, executable bits, bad and oversized objects,
exclusions and ordinary edits. The working file supplies comparison
bytes only. The bytes written to the copy come from Git.
