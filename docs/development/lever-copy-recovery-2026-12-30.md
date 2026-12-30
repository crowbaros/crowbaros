# Lever copy recovery and task starts, 30 December 2026

I repeated the [project copy checks](lever-project-copies-2026-12-30.md)
for [#1995](https://github.com/crowbaros/crowbaros/issues/1995) with
`2c4e6f6e1b`. This build protects the record on a retry and makes task
claims and database deletions durable. The earlier build, `4abdfa9359`,
flushed the record on first publication alone. I then checked the removal
rename on `8ef3edcf9d`, the cleanup worker on `7a9f5c8dee` and replies
during cleanup on `ae375d6615`.

The order in [step 3 of the first record](lever-project-copies-2026-12-30.md#what-can-survive-an-interruption)
describes the build tested there. From `2c4e6f6e1b`, [publication](../../lever/src/project/copies/stage.rs)
syncs the prepared directory first. It then checks the Git branch on a
retry, the source, the prepared folder's identity and permission to
rename. This puts the checks after the wait.

## Interruptions

I used the same disposable offline guest, fixture harness, release builds
and 2,000 small files as in the [first checks](lever-project-copies-2026-12-30.md#making-2000-small-files-durable).
I mounted a second Btrfs volume at `copies/` for these three cases so
flushing the working files could not flush Lever's database by accident.
I killed QEMU without shutting down the guest and booted the same disks.
Before starting Lever I checked the database and its write-ahead log
together on a scratch copy. The host and backing storage stayed up.
These checks exercise loss of guest memory on filesystems that honor
flushes. They cannot show how a physical drive behaves when it loses
power.

1. **A delegate takes a copy.** I committed the files in Git, launched
   a parent in a copy and gave one task a copy of its own. After Lever
   returned the child and its copy, a test writer put a unique file
   there, synced it and its directory and flushed the copies volume.
   The file was present on both reboots. On `4abdfa9359` the database
   still had the task hold and no thread that claimed the copy. Startup
   removed the folder, including that file. On `2c4e6f6e1b` one thread
   claimed it, the record said `used` and the new file survived startup.
2. **Lever stops before flushing the record.** I held the worker at
   entry to its second `syncfs`, killed Lever with SIGKILL and restarted
   it in the running guest. A retry with the same key published the
   prepared folder. I cut the guest immediately after success. Both versions
   kept all 2,000 files. With `4abdfa9359` the trace had no flush on
   retry and the database had no record on reboot. The next request
   made a second copy. With `2c4e6f6e1b` the trace showed a successful
   flush before the rename. I found one record and got the same ID back.
3. **Publication fails.** I injected `EIO` on the worker's final
   `renameat2`, checked the error reply, waited until the directory was
   empty, flushed the copies volume and cut the guest. The folder
   was gone on both builds. With `4abdfa9359` the record returned on
   reboot and the key gave a missing-files error. With `2c4e6f6e1b` the
   database stayed empty and the key worked again.

An initial fault aimed at the prepared directory hit the recovery
database on one build. I discarded that comparison and targeted the
publication rename on both. I also corrected the guest's handling of
a split syscall trace and its reporting of the claim count before
repeating those checks.

[Task starts](../../lever/src/store/threads/delegates.rs) use SQLite's
`synchronous=FULL` for the transaction that binds the child to its copy,
including [a task that waited](../../lever/src/store/threads/order.rs).
[Cleanup](../../lever/src/store/threads/projects/copies.rs) likewise
flushes a decision to keep the copy or to forget it before the removal
marker can disappear. These commits can wait on storage. Other writes
keep their original setting. Tests check the setting inside the
transactions and after success and rollback. The guest exercised an
immediate assignment. The queued case ran in the store tests.

### Keeping a removal visible after a crash

I repeated the failed publication, this time cutting the guest without
flushing the copies volume from the test. I also simulated a stop between
rename and sync by giving a complete, published copy its removal name
with Lever stopped, starting Lever and cutting the guest after cleanup.
In either case the record was gone on reboot.

| Build | Interrupted after | Folder at reboot | Folders after restarting Lever and repeating the key |
| --- | --- | --- | --- |
| `2c4e6f6e1b` | Failed publication | Prepared | 2 |
| `2c4e6f6e1b` | Startup cleanup | Published | 2 |
| `8ef3edcf9d` | Failed publication | Marked for removal | 1 |
| `8ef3edcf9d` | Startup cleanup | Marked for removal | 1 |

The first two left a folder Lever could no longer account for. In the
last two traces the sync of the parent directory finished before the
sync of the database log. The marker survived even though physical
deletion had finished in the guest. The next start removed it and the
key made a single, complete copy.

I also injected `EIO` on that directory sync during startup. The record
stayed in the database and the folder kept all 2,000 files under its
removal name. The next clean start removed both. The same key then made
a fresh copy.

### Removing a copy while other requests wait

I injected `EIO` at publication and held the parent directory sync
after the removal rename for six seconds. I timed a `status` request on
a second socket after checking which thread was in that sync.
On `8ef3edcf9d` it was the service thread. The reply took 6.009 s and
the sync was over. On `7a9f5c8dee` a worker was still in that sync
when the reply arrived, in under 1 ms. A request for the same key
returned `working`. Lever accepted Stop on an unrelated copy in under
1 ms while the first worker still waited. The fault also delayed the
other worker's own sync. Its original request got `cancelled` 6.022 s
after submission.

Both traces showed a successful directory sync before the database log
sync. On both builds the key made a complete copy after restart.
I repeated both cuts in the table on `7a9f5c8dee`. The marker survived
alone and the next start cleared it in each case. I also repeated one
round of four concurrent copies and checked the five Git trees including
the parent's.

In Lever's [service tests](../../lever/src/service/instances/projects/copies/tests.rs)
I held the parent sync until the test released it.
In one case publication had failed. In the other a delegate left two
copies unused. I sent Stop for an unrelated copy and advanced
its deadline while the removal worker and the cancelled worker were
both waiting. Lever delivered the cancellation error. The first copy's
key and record were still reserved. The descriptor for cleanup stayed
quiet, then woke the service on release.

With an unused copy waiting for removal, I started a task immediately
and another from the waiting list, both in new copies. On `dee57c5605`
a lookup of the waiting task's copy by ID failed even though the
database showed it as used. On `c79dc81cb1` I could look up both
copies and their owners while the removal worker still waited.

I then moved the source folder after preparation and let the deadline
pass during removal. On `c79dc81cb1` the person got a warning about a
slow save and the task got a timeout. On `ae375d6615` both got the
original error about the missing folder. The key and record stayed
reserved until removal finished. The five checks, including a failed
sync during normal service, each passed 30 times.

I repeated the stalled removal with a named Git branch. The failed
copy's record still reserved the branch while removal waited. On
`5dbcaf38a0` the [branch check](../../lever/src/service/instances/projects/copies.rs)
for a [waiting task](../../lever/src/service/delegation/order.rs) missed
the pending release before and after the deadline. On `86c0f1dfb9`
it recognized the pending release at both points. After
removal, another task made a copy on that branch. This test checks the
decision to retry and the next copy, with both a person's and a task's
failed copy. It passed 30 runs.

I checked a real two-minute deadline on the person socket in the guest.
I delayed the first `fsync` per thread by 13 s and the second `syncfs`
by 100 s. I forced the final rename to fail with `EIO`. I saw the
removal worker waiting in its sync 113.990 s after submission on
`7a9f5c8dee` and 113.984 s on `ae375d6615`. I checked the syscall
and the directory descriptor while the thread was stopped.

On `7a9f5c8dee` the request got a slow-save warning at 120.008 s.
On `ae375d6615` it got the I/O error at 120.007 s. At each reply
the database held the record, all 2,000 files were still under the
removal name and the key returned `working`. Both traces showed the
directory sync completing before the database log sync. The record
and folder were gone by 127.102 and 127.100 s respectively. A retry
after restart made one complete copy in each case.

The worker handles the removal rename and parent sync while Lever serves
requests. Startup still finishes recovery before serving. A durable
SQLite commit can still hold up the service loop. The deadline checks
cover workers stalled on storage and assume the service can run.

### The last directory sync

With `2c4e6f6e1b` on the original single volume I cut the guest just
before publication, immediately after success and after injecting `EIO`
on the final parent directory sync. All three recovered one record and
all 2,000 files. The third left the tree under its prepared name.
Retrying the key returned the same ID in each case.

## Late workers

I returned a complete copy to its prepared name with Lever stopped, synced
the filesystem and restarted Lever. I held the retry at the exit of its
directory `fsync` for eight seconds. Both `4abdfa9359` and `2c4e6f6e1b`
reported the folder check timeout after 5.006 seconds. After release,
`4abdfa9359` published the copy. On `2c4e6f6e1b` the folder kept its
prepared name. A fresh retry returned the same ID and all 2,000 files.

On `2c4e6f6e1b` I held the worker for 125 seconds on return from the
flush of the database filesystem during creation. The request got a save warning
after 120.102 seconds. By 126.108 seconds the worker had finished, with
no visible copy and no record. The trace showed the prepared folder
being set aside for removal. A retry after restart succeeded. As with
the first flush, the deadline bounds the wait for a reply while the
kernel can hold the worker longer. Injecting `EIO` at each `syncfs` in
turn gave an error, an empty list and a successful retry after restart.

## Repeating the measurements

I used the [same nine rounds of four copies](lever-project-copies-2026-12-30.md#what-lever-keeps-after-four-copies)
in the opposite order, starting with `2c4e6f6e1b` and then running the
base, `06ff11fb40`, in one boot. Memory is in MiB. Times show the
median and range in seconds.

| Build | Idle after 1 | Idle after 9 | Peak own | Peak total | Elapsed seconds | CPU seconds |
| --- | --- | --- | --- | --- | --- | --- |
| Base | 311.3 | 600.0 | 600.1 | 863.2 | 12.045 (11.518–15.740) | 38.76 (37.78–45.33) |
| `2c4e6f6e1b` | 223.0 | 228.4 | 263.5 | 492.9 | 12.347 (12.104–13.405) | 39.86 (39.50–40.87) |

Idle anonymous memory grew by 5.4 MiB from the first round to the ninth
with the changes and 288.6 MiB on the base. I counted the peak through
the wait for the tasks to finish and settle. The largest sample on
`2c4e6f6e1b` came after the replies in round nine. Through the two
replies alone the highest sample was 229.5 MiB.

The median rose by 0.302 s (2.5%), within the range of these runs.
Seven of the nine rounds took longer than the corresponding round on
the base. The base had the two slowest rounds. I cannot rule out a small
cost. Both builds reached 32 threads. The harness and command inherited
no allocator settings. I checked all 37 copies of each build against the
same Git tree, including the index and working files.

I repeated the nine rounds with the base first, followed by
`ae375d6615` in the same boot.

| Build | Idle after 1 | Idle after 9 | Peak own | Peak total | Elapsed seconds | CPU seconds |
| --- | --- | --- | --- | --- | --- | --- |
| Base | 321.3 | 638.0 | 645.2 | 861.1 | 12.077 (11.518–12.642) | 38.73 (37.92–40.98) |
| `ae375d6615` | 221.6 | 228.9 | 230.5 | 494.2 | 12.527 (12.400–13.324) | 40.52 (40.07–41.71) |

Idle anonymous memory grew by 316.7 MiB on the base and 7.3 MiB with
the changes. The median time rose by 0.450 s (3.7%). This time eight
rounds took longer and the median CPU time rose by 1.79 s. The ranges
overlap, but both orders suggest a cost for four simultaneous copies.

I checked all 37 Git trees, working files and indexes on each build.
Neither the harness nor its command had allocator settings. After the
last round I looked up the parent's copy and all 27 delegates' copies by
ID. Each returned the owner recorded in the database. The default list
showed ten copies on both builds, the parent's and the nine made for
the person.

### Sharing the allocator

To separate the cost of the allocator from the other changes, I used
three release builds of `ae375d6615` in a single boot. I varied only the
second argument to `mallopt(M_ARENA_MAX, …)`. I ran nine rounds per
build in the order shown. Zero lets glibc choose the limit. Times show
the median and range in seconds, memory in MiB.

| Arena limit | Idle after 1 | Idle after 9 | Growth | Peak own | Peak total | Elapsed seconds | CPU seconds |
| --- | --- | --- | --- | --- | --- | --- | --- |
| One | 224.0 | 229.7 | 5.7 | 229.7 | 493.6 | 12.323 (11.936–12.881) | 39.98 (38.96–40.68) |
| Two | 227.9 | 304.2 | 76.4 | 304.3 | 567.6 | 12.327 (11.948–18.227) | 39.18 (38.48–52.78) |
| Automatic | 256.4 | 664.7 | 408.3 | 676.7 | 927.9 | 12.066 (11.539–12.566) | 38.83 (37.72–39.88) |

With one arena Lever retained 435.0 MiB less than with the automatic
limit after round nine. The median took 0.257 s longer (2.1%) and
used 1.15 s more CPU time. Two arenas left 74.6 MiB more than one.
Most of that increase happened in the second round. The median was
within 4 ms of one arena. I kept the 18.227 s round in the results.
I cannot attribute that outlier or all of the timing difference to the
allocator. The runs were consecutive and host load can change.

One arena kept idle growth smallest. Both larger limits cost memory
at rest and the two-arena trial showed no improvement in median elapsed
time. All three reached 32 threads. I verified all 37 Git copies and
28 owner lookups in each run. Neither the harness nor its command
inherited allocator settings.

### Small files and sensitive files

Three repeats with the 2,000 files gave these times in seconds. Each
copy had the right bytes, file count, exclusions and list entry. The
busy writer completed between 28 and 31 writes during each request.

| Build | Idle | Busy |
| --- | --- | --- |
| Base | 0.361, 0.360, 0.379 | 0.618, 0.589, 0.573 |
| Before the record flush, `f8eed84f22` | 0.391, 0.360, 0.364 | 0.544, 0.571, 0.613 |
| `2c4e6f6e1b` | 0.366, 0.387, 0.391 | 0.585, 0.560, 0.589 |

Compared with the base the median was 26 ms higher on idle storage
and 4 ms lower with the writer. The samples are too few to establish a
speed difference.

On the base and `2c4e6f6e1b` I repeated the comparison of the
[near-limit sensitive file](lever-project-copies-2026-12-30.md#comparing-a-tracked-file-with-a-sensitive-name)
with CRLF. Peak anonymous memory fell from 131.9 to 67.7 MiB for one
copy and 518.0 to 261.5 MiB for four. The last-byte edit gave the same
peaks. Idle memory stayed below 7 MiB on both builds. The only
`sensitive-edit` was the last-byte change. Every output file and index
entry matched the committed blob.
