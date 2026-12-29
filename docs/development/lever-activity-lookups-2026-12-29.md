# How far Lever reads to record an act or find a saved session

On December 29, 2026, recording a new act in a thread of 10,000 acts went from
60,387 SQLite instructions to 413 once Lever kept
[lookup indexes](../../lever/README.md#which-databases-lever-opens). Finding
the threads of 2,500 listed sessions went from 9.4 million to 52,500. The
baseline is `28e857b7f41e`.

Every number comes from Lever's own functions on made-up histories, with the
SQLite 3.53.2 that Lever bundles, in a test build. An instruction is one
statement step (`SQLITE_STMTSTATUS_VM_STEP`). CPU is the thread's own, the best
of five rounds, on a desktop with other builds running. Read it as a size, not
as a benchmark.

## Recording an act

Each thread has ten acts a turn, and each act 2,000 bytes of detail. The mixed
thread adds, for every 100 acts, 50 thoughts, 5 subagents, 2.5 notes with a
place, 2 steers, 2 groups of 2 tasks and 1 compaction.

| Instructions | 1,000 before | 10,000 before | 1,000 after | 10,000 after |
| --- | ---: | ---: | ---: | ---: |
| Next place, acts only | 6,130 | 60,130 | 136 | 136 |
| Next place, all seven sources | 10,187 | 100,817 | 166 | 166 |
| New act, acts only | 6,387 | 60,387 | 413 | 413 |
| New act, all seven sources | 10,444 | 101,074 | 443 | 443 |
| Update to the oldest act | 5,235 | 50,235 | 220 | 220 |
| Update to the newest act | 5,235 | 50,235 | 220 | 220 |
| Late update that matches no act | 11,404 | 110,404 | 420 | 420 |

At 10,000 acts a new act took 19 ms of CPU before and 0.25 ms after. The time
fell more than the instructions did, because the old lookup read past each
act's detail to reach its place. An update to the oldest act went from 1.3 ms
to 0.1 ms.

Tasks have no thread of their own to index. Lever saves a group and all its
tasks in one transaction, gives each task the next place, and never moves
either. So the last task of a thread's newest group has the newest place of
all its tasks, and Lever reads only that one.

## Which indexes

- `acts(thread_id, harness_call_id, seq)` answers an update from its first
  row. The turn is not in it, because turn 2 can receive a later act than
  turn 3. As a plain index it was also chosen to look for a background command
  before a copy is removed, which then read a thread's acts by call ID instead
  of by turn. With `WHERE harness_call_id IS NOT NULL`, which is true of every
  act, only a query that names a call can use it.
- `acts(thread_id, seq)` as a plain index made SQLite read a whole thread to
  find the acts of one turn in order. With `WHERE seq > 0`, only the query that
  asks for the next place can use it.
- Thoughts have the same index, as the second most common source. Indexes on
  compactions, subagents, steers and notes save another 9,126 instructions in
  the mixed thread of 10,000 acts. Those rows are rare, so the indexes are
  seldom written.

The plans of statements recorded from part of the store's tests were compared
with and without the indexes. Sixteen different statements got another plan.
Each ran on 1,000 and 10,000 acts, whose call IDs sort against their order, and
on 300 and 3,000 threads. All gave the same rows, and none took over 2% or 14
instructions more. Most are the lookups here and searches by session.
The rest count the threads or list them, and read every thread either way.

## Finding a saved session

One listing with one account and one thread for each session, through the code
that applies a listing. The instructions are those of the lookup alone.

| Sessions | Known before | Known after | Missing before | Missing after |
| ---: | ---: | ---: | ---: | ---: |
| 500 | 383,750 | 10,500 | 379,250 | 6,500 |
| 1,000 | 1,517,500 | 21,000 | 1,508,500 | 13,000 |
| 2,500 | 9,418,750 | 52,500 | 9,396,250 | 32,500 |

Applying a listing of 2,500 known sessions took 717 ms of CPU before and
364 ms after.

One query for a whole listing, with the IDs as a JSON array, was also tried on
2,500 sessions, all known. Without the index it took 25 million instructions,
more than asking one by one. With the index it took 42,512 and 4 ms, against
55,000 and 33 ms one by one. It was not built. It would save under 30 ms on a
listing that long, and a session that is listed twice would no longer see the
thread its first entry made.

## What the indexes cost

| | Without | With |
| --- | ---: | ---: |
| CPU for one plain insert into `acts` | 51 µs | 79 µs |
| File growth for 2,000 acts with almost no detail | 344,064 bytes | 487,424 bytes |
| File with 10,000 acts, mixed | 46.8 MB | 47.6 MB |
| File with 100,000 acts, mixed | 460 MB | 468 MB |

A short thread pays that insert cost with little to win. A new act through
`record_act` in a thread that grew from 10 to 510 acts measured 257 µs without
the indexes and 324 µs with them, in one run each.

The first start with an existing file builds the indexes. Later starts find
them there.

| Acts in the file | First start | Next start |
| ---: | ---: | ---: |
| 1,000 | 33 ms | 10 ms |
| 10,000 | 72 ms | 20 ms |
| 100,000 | 522 ms | 127 ms |

When the disk has too little room for the indexes, Lever opens the database
without them, writes one line to its log and tries again at the next start. On
a 40 MB test disk with 1.5 MB free, the attempt left SQLite's write-ahead log
holding all of it. Lever empties that log after a failed attempt, which gave
the 1.5 MB back.

## Not measured

Memory, a cold disk, a real history, several pages of a listing, and how long
Stop takes while output comes in.
