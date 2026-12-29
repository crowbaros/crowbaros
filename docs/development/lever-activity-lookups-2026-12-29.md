# How far Lever reads to record an act or find a saved session

On December 29, 2026, recording a new act in a thread of 10,000 acts went from
60,387 SQLite instructions to 406 once Lever kept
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
| Next place, acts only | 6,130 | 60,130 | 132 | 132 |
| Next place, all seven sources | 10,187 | 100,817 | 494 | 3,554 |
| New act, acts only | 6,387 | 60,387 | 406 | 406 |
| New act, all seven sources | 10,444 | 101,074 | 768 | 3,828 |
| Update to the oldest act | 5,235 | 50,235 | 220 | 220 |
| Update to the newest act | 5,235 | 50,235 | 220 | 220 |
| Late update that matches no act | 11,404 | 110,404 | 413 | 413 |

At 10,000 acts a new act took 19 ms of CPU before and 0.25 ms after. The time
fell more than the instructions did, because the old lookup read past each
act's detail to reach its place. An update to the oldest act went from 1.3 ms
to 0.1 ms.

What still grows after the change is the tasks, about 17 instructions for each
group of two. Tasks have no thread of their own to index.

## Which indexes

- `acts(thread_id, harness_call_id, seq)` answers an update from its first
  row. The turn is not in it, because turn 2 can receive a later act than
  turn 3.
- `acts(thread_id, seq)` as a plain index made SQLite read a whole thread to
  find the acts of one turn in order. With `WHERE seq > 0`, only the query that
  asks for the next place can use it.
- Thoughts have the same index, as the second most common source. With only
  those two, the next place in the mixed thread of 10,000 acts took 12,680
  instructions and 0.25 ms. Indexes on compactions, subagents, steers and notes
  brought it to 3,554 and 0.15 ms. Those rows are rare, so the indexes are
  seldom written.

Of 3,377 different statements recorded from part of the store's tests, 91 got
another plan. They are the lookups here, searches by session that no longer
scan every thread, and reads of a whole thread or table through a smaller
index. None reads more rows than before.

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
| CPU for one plain insert into `acts` | 75 µs | 113 µs |
| File growth for 2,000 acts with almost no detail | 331,776 bytes | 495,616 bytes |
| File with 10,000 acts, mixed | 46.8 MB | 47.6 MB |
| File with 100,000 acts, mixed | 460 MB | 468 MB |

A short thread pays that insert cost with little to win. A new act through
`record_act` in a thread that grew from 10 to 510 acts measured 257 µs without
the indexes and 324 µs with them, in one run each.

The first start with an existing file builds the indexes. Later starts find
them there.

| Acts in the file | First start | Next start |
| ---: | ---: | ---: |
| 1,000 | 44 ms | 14 ms |
| 10,000 | 141 ms | 34 ms |
| 100,000 | 752 ms | 198 ms |

## Not measured

Memory, a cold disk, a real history, several pages of a listing, and how long
Stop takes while output comes in.
