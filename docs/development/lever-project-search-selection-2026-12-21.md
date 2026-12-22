# Finding the same saved reply after results move

**Checked** 2026-12-21 on `1272da943d467db16fa1cb4b99a11540012c4bea` over
`260a21cad6544ad852d92fb1c43f43113831413d` on main for
[#1325](https://github.com/crowbaros/crowbaros/issues/1325).

## The drawer

I ran [the project search check](../../lab/void/scenarios/project_search.py)
on a fresh build with a disposable guest. The desktop log and results
recorded three passes. I opened all five captures in order. Ctrl+K and
`heron` showed one matching reply in each of two projects. Tab kept just
the current project. Enter showed the highlighted word in reply 2 of
160 with the following turns below. Alt+Left restored the search field,
project and selected result. After Tab and Escape, I could type
“ here” at the end of “Keep the last paragraph”. Search, opening the
reply and returning started no harness or Model request.

## The selection moves to another page

In another fresh guest I searched for `strasse`. I inspected all nine
captures. The three checks passed.

| Frames | Input and result |
| --- | --- |
| 01–03 | The drawer found `Straße` in two projects. I pressed Tab and opened the match in the first project. The highlight covered the original word in “The first stop is on Straße am See.” |
| 03a–03b | I stopped Lever while reading. The drawer kept the highlight and reported the lost connection. While the service was down I inserted 65 matching replies into another thread in the same test store. I restarted Lever. The connection warning cleared. |
| 04 | Alt+Left returned to the query on page three. The drawer offered **Previous messages** and selected the original excerpt below another reply containing `Straße`. |
| 05–06 | Enter opened the same second reply in the original thread. I went back again and saw the same selection. |
| 07 | I pressed Escape and typed at the end of my original draft. No harness or Model request started. |

## Changing a result while reading it

I repeated the [long passage check](lever-project-search-position-2026-12-21.md)
and the [two restarts](lever-project-search-return-2026-12-21.md#reconnecting)
in two more disposable guests. I inspected the 15 captures from the
first run and the 11 from the second. All eight checks in the first
and all three in the second passed.

- I opened `blue heron` at byte 126,004. The label **Match in the saved
  reply** and the highlight were both visible. Alt+Left restored the
  scoped search. Moving the thread to the other project removed the
  excerpt. Tab showed both matches in the other project.
- I opened the moved result, then archived the thread. Back from the
  thread list returned to the search field. The drawer said the old
  result was unavailable. Enter left the other excerpt unopened.
  Down selected it. Enter showed the literal match at byte 5,829,
  below an earlier line that looked the same after Markdown rendering.
- Deleting the thread took me to the list. Alt+Left showed the query
  with neither excerpt. Escape let me finish the draft.
- I restarted Lever while looking at results for `heron` in one project.
  While offline, the drawer said saved messages were unavailable on
  this machine. The same selected result returned without more typing.
  I opened it, searched again for `another blue` across all projects
  and restarted Lever again. The second query and excerpt returned.
  I dismissed the second query and saw the first highlight. Alt+Left
  restored the first scoped search. The original draft regained focus
  after Escape.

Across all four runs I inspected 40 frames and saw 17 checks pass.
All stores held synthetic data on the local machine. I did not run
a remote search.

## Original spelling and position

I used the optimized Lever from the desktop build and a local store with
160 turns. I put a known phrase in both sides of each turn, surrounded
by varying lengths of UTF-8 text. For every query I checked ten pages
of 32 results against the original byte strings, including their order,
excerpts and links.

- The four queries from the [passage checks](lever-project-search-passages-2026-12-21.md)
  covered punctuation, non-Latin text, the Kelvin sign and a 512-byte
  query. All 1,280 positions matched. I opened 168 of them.
- I searched for `ΟΣ`, `ος` and `οσ` inside `ΚΟΣΜΟ`, for `STRASSE`
  inside `Straße` and for `FLÜGEL` inside `ﬂügel`. Two more searches
  covered a Greek letter with two diacritics and a word ending in
  sigma. All 2,240 positions matched. I opened 294 of them.

Each opened passage was a slice of the original text at the reported
offset, with up to 192 bytes before the match and 512 after it. I saw
no duplicate or skipped results. Some matches started more than 190,000
bytes into the message.

## Changes while searching

I repeated the [connection checks](lever-project-search-connection-2026-12-21.md)
with 9,744 turns. A second client moved, archived or deleted a thread
while the first was waiting for a list of Models. I received no stale
excerpt and could not open the old link. The moved reply opened in its
new project. When a whole page of matches disappeared, the next visible
reply opened. A client that paused reading also received only visible
results, including when it had finished sending requests. After four
readers disconnected, four new searches could start.

In eight [scripted turns that made a project](lever-project-search-return-2026-12-21.md#when-a-turn-makes-a-project),
the person could search for and open the thread by title or passage
while the turn was active. The old link failed during the turn and
after Stop. The new link remained valid.

## Requests while typing

I sent 40 misses a millisecond apart, then a match, then the request
on the same connection. The times below are milliseconds between
sending that request and receiving its acknowledgement.

| Request | Trials | Median | Maximum |
| --- | ---: | ---: | ---: |
| Status | 8 | 1.79 | 4.23 |
| Stop all | 8 | 2.23 | 4.26 |
| Answer a prompt | 4 | 0.34 | 0.37 |
| Stop the active turn | 4 | 0.91 | 2.99 |

Every burst returned the final match. Only the four scripted prompts
reached the harness. On separate connections both controls answered
before the final results in all 20 trials.

## Timing

I ran [the release timing check](../../lab/void/search_timing.py)
four times. Each cell gives the median and p95 in milliseconds for 20
samples after one warm-up. The clock runs from input until GPUI lays
out a result or the empty state. It excludes compositor presentation
and display time.

| Fixture and search | Run 1 | Run 2 | Run 3 | Run 4 |
| --- | ---: | ---: | ---: | ---: |
| 20 threads, all projects | 4.31 / 5.24 | 4.19 / 4.96 | 5.08 / 5.91 | 4.48 / 5.13 |
| 20 threads, one project | 4.05 / 4.86 | 4.16 / 5.44 | 4.74 / 6.52 | 4.28 / 5.69 |
| 20 threads, absent word | 4.55 / 5.53 | 4.35 / 5.20 | 5.20 / 6.33 | 4.38 / 5.27 |
| 600 threads, all projects | 6.21 / 7.08 | 6.13 / 6.95 | 8.04 / 11.40 | 6.83 / 8.02 |
| 600 threads, one project | 5.48 / 6.65 | 5.26 / 6.60 | 7.71 / 9.16 | 5.32 / 7.78 |
| 600 threads, absent word | 5.76 / 6.91 | 6.25 / 6.99 | 7.32 / 9.97 | 6.69 / 8.01 |
| 600 threads with long history, all projects | 25.17 / 26.81 | 24.53 / 25.96 | 25.41 / 27.56 | 25.17 / 26.23 |
| 600 threads with long history, one project | 14.89 / 18.76 | 12.96 / 16.25 | 12.35 / 13.93 | 12.60 / 13.50 |
| 600 threads with long history, absent word | 25.57 / 27.41 | 24.26 / 25.39 | 26.15 / 27.77 | 27.66 / 32.17 |

There were 179 turns in two projects in the small store. The two larger
stores spanned 30 projects with 759 and 9,744 turns respectively.
Other builds and tests ran during these measurements. The longest
global search that found a match took 27.94 ms. The longest sample
overall was 32.59 ms for an absent word in the longer history. These
measurements describe this workload and do not establish a speedup.
