# Project search during other drawer requests

**Checked** 2026-12-21 on `448ba56abc1551dbf884508e6556b65489e037e2`, based on `9048d31d0b2f0286ee3dcf4972e5409aac40c8bd` on main.

## What I exercised

The [earlier Stop check](lever-project-search-passages-2026-12-21.md)
exercised the service directly. I repeated it over the drawer's framed
connection. On `2ecb07455` each search on that connection held up
the next request, even after the drawer sent a new query.

For [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
I used an optimized Lever from a fresh desktop build and the
[large history fixture](../../lab/void/search_timing.py). Its 30 projects
have 600 threads and 9,744 saved turns, with 9,678,451 bytes of messages
and replies. I opened a new local store for each trial set. All history
and harness traffic was scripted.

A single surface connection carried the same framed requests as the
drawer. Each burst consisted of 40 distinct searches without matches,
about 1 ms apart, followed by a search for `heron`. After 5 ms I sent
the other requests without waiting for a search reply. I timed each
acknowledgement from just before sending the request. The status and
Stop all pair share a start time. This exercises the queue under load.
Typing speed and presentation are outside this check.

In eight bursts with no active turns, I sent `status` and `stop-all`
together. In four more scripted turns I sent a burst while the harness
waited for an answer, chose **Allow once**, confirmed the scripted
reply, sent another burst and stopped the active turn. I checked the
stopped event and the harness prompt count. Each final search had two
matches in different projects, including the word beginning at byte
126,009 of the long reply.

## Results

| Request | Bursts | Median at `2ecb07455` | Median at `448ba56ab` | Maximum at `448ba56ab` |
| --- | ---: | ---: | ---: | ---: |
| Status | 8 | 781.11 ms | 2.88 ms | 5.34 ms |
| Stop all | 8 | 781.12 ms | 4.36 ms | 5.58 ms |
| Answer | 4 | 801.00 ms | 1.22 ms | 2.74 ms |
| Stop an active turn | 4 | 922.32 ms | 3.74 ms | 8.06 ms |

At `2ecb07455`, all 41 searches in each burst returned before the
acknowledgement. At `448ba56ab`, each burst returned just its final
search. The acknowledgements and the expected text or stopped event
arrived before the search result. The log showed four prompts for
the four scripted turns. No search started a harness.
These local measurements include scheduling and socket time. They do
not set a latency bound.

## Changes while a reply waited

On `46eb8abad`, a scripted model list held the search reply for about
1,400 ms. A second client archived one matching thread at 182 ms. The
client received its old excerpt even though the link no longer opened.

On `448ba56ab` the same check returned just the visible match. Moving,
archiving and deleting the hit during a scoped search each left an
empty result in the original scope and an old link that would not open.
After a move the new link opened in the destination. With 36 more
matching messages in the archived thread, the scan passed the stale
first page and returned the one older visible match. Its link opened
normally.

Eight list replies of about 250 kB each filled the output buffer. An
archive during the wait removed the stale match both when the client
kept the connection open and when it closed only its sending side.
With four blocked readers I measured no increase in the service's CPU
time over half a second.
All four search slots were reusable after disconnecting those readers.
The check ran with both a short result and one with more pages.

The [framed tests](../../lever/tests/in_process/service_in_process/history/search/peer.rs)
use Unix socket pairs, SQLite and a fake harness. They also cover 76
stale matches with and without an older visible hit, buffered cancellation
and replacement, half-close, ordinary reply ordering, exclusion of blocked
workers from polling, reuse of a slot on disconnect and a successful
write-ahead log checkpoint after the paused readers go away.

## Literal text across pages

In the small fixture I gave each message and reply of the 160-turn
thread a different amount of text before and after four phrases.
I varied the width of the characters, including ones that change
length when lowercased. In turn two I put the phrases after more than
190,000 UTF-8 bytes. I searched the project for `mesa_100%`,
`植树🌊`, `kélvin ✈️` and 128 copies of 🌳, the 512-byte limit.
The stored text used `MesA_100%` and `KÉLVIN ✈️`.

Each query returned ten pages of 32 matches in order. I checked all
1,280 excerpts, link positions and original spellings. No position
was missing or duplicated within a query. I opened 168 links, covering
the first two turns, the last two and each multiple of nine. Each
passage matched the corresponding slice of the original bytes, with
up to 192 bytes of context before and 512 after the phrase.

## Input to visible result

Two clean runs of the [release driver](../../lab/void/search_timing.py)
timed from the first simulated key to a visible GPUI result or empty
state in a 427 × 860 window. Each query had one warm-up and 20
measured trials per run. The driver also checked that the older match
opened in view and going Back recovered the selection and draft.
Times are milliseconds. The p95 is sample 19 in ascending order.

| Projects | Threads | Turns | Bytes | Query | Median | p95 | Repeat median | Repeat p95 |
| ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 2 | 20 | 179 | 3,855 | All projects, heron | 5.10 | 5.83 | 5.09 | 7.05 |
| 2 | 20 | 179 | 3,855 | Workshop-01, heron | 4.47 | 5.67 | 5.33 | 6.88 |
| 2 | 20 | 179 | 3,855 | All projects, egret | 4.79 | 5.97 | 5.63 | 6.92 |
| 30 | 600 | 759 | 24,155 | All projects, heron | 11.28 | 14.67 | 7.62 | 11.11 |
| 30 | 600 | 759 | 24,155 | Workshop-01, heron | 8.46 | 10.73 | 7.10 | 9.27 |
| 30 | 600 | 759 | 24,155 | All projects, egret | 15.21 | 26.57 | 7.02 | 8.97 |
| 30 | 600 | 9,744 | 9,678,451 | All projects, heron | 31.20 | 38.84 | 28.77 | 36.61 |
| 30 | 600 | 9,744 | 9,678,451 | Workshop-01, heron | 24.37 | 32.88 | 14.97 | 18.76 |
| 30 | 600 | 9,744 | 9,678,451 | All projects, egret | 27.06 | 37.35 | 27.40 | 32.08 |

The base did not offer passage search. The two longest-history scoped
medians differed by 9.40 ms. These measurements include local socket
traffic and GPUI layout. They exclude physical input, compositor
presentation, display latency and motion.

## Drawer during a move, archive and deletion

I ran the [desktop search scenario](../../lab/void/scenarios/project_search.py)
on a fresh build. All three checks passed. I inspected the five numbered
captures in order. Ctrl+K and `heron` showed matches in two projects.
Tab left one match. Enter showed the word highlighted in the second
reply of 160, with the question and later turns visible. Alt+Left
restored the same selection. Tab, Escape and typing “ here” extended
the original draft.

I also used a fresh build with the same scenario and an extended local
driver. I enabled `history=True` in the small fixture and sent the move,
archive and deletion through the person's connection while the palette
remained open. The only match in the long reply started at byte 126,009.
All eight checks passed. I inspected all twelve captures in order.

| Frame | What I saw |
| --- | --- |
| 01–04 | The scoped search opened **Match in the saved reply**. The word was highlighted between nearby sentences. Back restored the same selected excerpt and the draft. |
| 05 | Moving that thread to Workshop-02 removed it from Workshop-01. The palette said “That result is no longer available.” |
| 06 | Tab showed both replies in Workshop-02. |
| 07, 07a | Archiving the selected thread removed its excerpt. The remaining reply was unselected. Enter left the palette open. |
| 07b, 08 | Down selected the other result. Enter opened its highlighted reply in Workshop-02. |
| 09 | After Back, deleting the remaining thread removed its excerpt and showed the unavailable result message. |
| 10 | Escape and typing “ here” left “Keep the last paragraph here” in the original Workshop-01 draft with the caret at the end. |

My first extended run timed out waiting for Enter to open the other
reply in frame 07. The [keyboard check](../../apps/shell/src/drawer/render/tests/projects/search.rs)
requires a new selection when the target disappears. I repeated the
run with Down before the second Enter. Focus stayed in the search field
until I opened a result or dismissed the palette. The excerpts fit on
screen and the updates started no harness or Model request. All changes
were confined to the disposable fixture.
