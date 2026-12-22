# Opening the saved words and returning to the selected result

**Checked** 2026-12-21 on `6b7b0f92d3df293ba08aac1ba9e3f5416489a6c3` over `9048d31d0b2f0286ee3dcf4972e5409aac40c8bd` on main.

## Reading a match

For [#1325](https://github.com/crowbaros/crowbaros/issues/1325) I ran
`lab/void/desktop_check.py --only project-search` on a fresh build.
All three checks passed. In the five captures, Ctrl+K found `heron` in
two projects. Tab narrowed it to one. Enter showed the highlighted
word in reply 2 of a 160-turn thread. Alt+Left returned to the selected
excerpt with the search field focused. I widened the search, dismissed
it and typed in the original draft.

I repeated the [move, archive and delete walkthrough](lever-project-search-connection-2026-12-21.md)
in a second disposable guest. I searched for `blue heron`. The first
thread had it at byte 126,004. The other reply started with
`First: blue **heron**.` and ended 92 sentences later with
`Second: blue heron. This is the saved match.` The literal match in
that reply starts at byte 5,829.

All eight checks passed. I inspected the twelve captures in order.

| Frames | What I saw |
| --- | --- |
| 01–04 | Both projects had an excerpt. Tab scoped the results. Opening the old reply showed the label and highlighted the words beyond the initial text. Back restored the scope and selection. |
| 05–06 | Moving the thread cleared the old result. Tab showed both excerpts in the destination project. |
| 07, 07a, 07b | Archiving the selection left no row selected. Enter kept the search open. Down selected the remaining excerpt. |
| 08 | The drawer showed **Match in the saved reply** and highlighted the words after “Second”. |
| 09–10 | Back and deletion cleared the final match. Escape restored the draft and I typed “ here” at the end. |

On `d2414911a` the correct words were highlighted in frame 08, but the
label was above the visible area. The [passage tests](../../apps/shell/src/drawer/render/tests/projects/search/passages.rs)
check the bounds of the label, the adjacent text and the matching lines.
For a passage taller than the reading area the matching line takes
priority.

The [keyboard check](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
opens a title while Lever is still searching its messages. It opens
Ctrl+K again, types another query, dismisses it and goes back. A new
request kept the first query, project and page. A late answer to the old
request could not replace the results. The original title stayed selected,
and closing search kept the draft and its text selection.

## Timing

I ran [the timing check](../../lab/void/search_timing.py) with optimized
binaries, one warm-up and 20 samples for each size and scope. The clock
ran from input through GPUI layout. It excludes compositor presentation
and the physical display. The small fixture had 20 threads in two
projects. The larger fixture had 600 threads in 30 projects, with 9,744
turns in the long history run.

Times are milliseconds. Each cell gives the median and p95.

| Fixture and search | Run 1 | Run 2 |
| --- | ---: | ---: |
| 20 threads, all projects | 4.87 / 6.61 | 6.84 / 9.38 |
| 20 threads, one project | 4.69 / 5.51 | 5.23 / 8.00 |
| 20 threads, absent word | 4.71 / 8.09 | 6.00 / 8.46 |
| 600 threads, all projects | 6.52 / 7.78 | 16.24 / 23.49 |
| 600 threads, one project | 6.51 / 8.45 | 11.14 / 14.23 |
| 600 threads, absent word | 6.57 / 7.50 | 12.21 / 14.29 |
| 600 threads with long history, all projects | 30.14 / 32.47 | 71.28 / 163.55 |
| 600 threads with long history, one project | 15.13 / 17.76 | 33.00 / 45.73 |
| 600 threads with long history, absent word | 29.60 / 39.72 | 76.35 / 121.86 |

Concurrent builds and test runs can affect these times. On
`d2414911a`, global search of the long history took 91.04 and 63.90 ms
at the median, with p95 of 384.00 and 128.56 ms. With less competing
work, the same binaries and fixtures gave 33.75 and 33.93 ms at the
median and 47.43 and 40.10 ms at p95. These measurements set no
latency guarantee.

Both guest runs used disposable local stores. The checks counted
harness starts and scripted requests before and after the search.
Neither count increased. No remote machine or live Model was involved.
