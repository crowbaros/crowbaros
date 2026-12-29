# How much Lever writes as a reply comes in

On December 29, 2026, quadrupling the answer from 8 KiB to 32 KiB grew
Lever's SQLite write-ahead log (WAL) by 4.2 to 4.3 times as much with
[short batches](../../lever/README.md#how-much-of-a-streamed-reply-survives-a-restart).
The same streams grew it by 8.9 to 9.8 times as much on `5c058ac3f795`.

## What each harness sent

Each installed client ran in a fresh temporary home with only loopback
networking. A local scripted Model sent server-sent events about 5 ms
apart. The events carried 1, 3, 5, 7, 8, 10, 12 and 18 ASCII bytes in
that order, repeated to the requested length. No personal credentials,
saved conversations or hosted inference were involved.

The counts below are nonempty text pieces at the **client's output**.
The byte sizes describe how the clients pass along or combine these
particular inputs. Real providers can choose different sizes and timing.

| Harness | Pieces at 8 KiB | Pieces at 32 KiB | Median bytes | 95th percentile bytes | Range in bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Codex CLI 0.180.0 | 1,024 | 4,096 | 7.5 | 18 | 1–18 |
| Claude Code 2.1.358 | 1,024 | 4,096 | 7.5 | 18 | 1–18 |
| Antigravity CLI 1.6.4 | 1,024 | 4,096 | 7.5 | 18 | 1–18 |
| OpenCode 2.6.7 | 54 | 211 | 155 | 176 | 1–200 |

Codex used Responses and emitted `item/agentMessage/delta` on its app
server. Claude Code used Messages and emitted `text_delta` in stream JSON
with partial messages enabled. Antigravity used Gemini streaming and
OpenCode used OpenAI-compatible chat completions. Both emitted ACP
`agent_message_chunk` updates. OpenCode's largest piece was 200 bytes
in the short run and 195 in the long run. Its median gap was about 100 ms.

## What reached the database and the drawer socket

Record the arrival time on a monotonic clock and UTF-8 size of each
piece. Replay those sizes at the recorded intervals through a scripted
ACP harness speaking to the production Lever binary. Use a fresh state
directory for each run. Pause the harness after it receives the prompt,
start a read transaction on a separate SQLite connection and read
`turns` to hold the snapshot. This keeps SQLite from recycling the WAL.
Measure the increase in the size of `-wal` from releasing the first
piece through the `done` event on the surface socket. Release the
snapshot and check the saved answer length and final state.

Both builds used the development profile. Each cell gives bytes from
one replay, including the end of the turn, thread updates, 4,096-byte
pages and 24-byte frame headers. Checkpoint writes, filesystem writes
and the storage device's own work are outside this measure. Scheduling
can move pieces between batches.

| Harness trace | 8 KiB before | 8 KiB batched | 32 KiB before | 32 KiB batched |
| --- | ---: | ---: | ---: | ---: |
| Codex | 10,802,640 | 560,320 | 106,205,360 | 2,385,480 |
| Claude Code | 10,802,640 | 568,560 | 106,205,360 | 2,385,480 |
| Antigravity | 10,802,640 | 564,440 | 106,205,360 | 2,369,000 |
| OpenCode | 630,360 | 346,080 | 5,615,560 | 1,462,600 |

The batched build was `672e53fec182`. Every replay ended with the
full answer. The surface socket delivered the same sequence of piece
sizes both times. For the three clients passing along small pieces,
median gaps on the long replay were 5.13–5.14 ms before and 5.14–5.15 ms
with batching. OpenCode's were 100.47 and 100.54 ms. These are delivery
times at the socket. This check did not measure rendering in the drawer.

For a separate check of thought storage, the scripted ACP harness sent
the Codex answer trace as one continuous thought using
`agent_thought_chunk`. This reused the measured sizes and timing without
asking a Model to reason. For 8 KiB and 32 KiB, respectively, the WAL
grew by 10,757,320 and 106,019,960 bytes on the base, and by 589,160
and 2,496,720 bytes with batching. Every piece reached the socket in
order and each run saved one thought of the expected size.

The [store checks](../../lever/src/store/tests/streaming.rs) exercise
both answers and thoughts with eight-byte pieces, requesting a save
every ten pieces. They also cover mixed UTF-8 words and activity
positions. The [service check](../../lever/tests/in_process/service_in_process/streaming.rs)
compares a live resume with a separate database reader while the timer
is pending. The [process check](../../lever/tests/suite/turns_and_sessions/streaming.rs)
compares a drawer stream with the thread reopened after completion,
Stop, harness exit or a kill once an idle stream has reached the WAL.
