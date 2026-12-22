# Finding a saved reply after a read fails

**Checked** 2026-12-21 on `a30a8e6f38fd6efc7729b2fc0538d828a5fd5e95` over
`0341a0983a4dc60b789c1dfa606b803e31fd9a67` on main for
[#1325](https://github.com/crowbaros/crowbaros/issues/1325).

## Retrying from the drawer

I ran [the project search check](../../lab/void/scenarios/project_search.py)
and a separate check for a failed read. Each used a fresh build in a
disposable guest with synthetic saved messages. Both desktop logs recorded
four passes and no failures. I inspected all ten captures from each run
in order. Only the setup probe started a harness. No live Model ran.

The first run repeated the [draft and move check](lever-project-search-back-2026-12-21.md).
The highlight stayed on “heron” in reply 2 of 160 across a restart.
After I removed the result, Alt+Left showed the other result without
selecting it. Back and Escape restored the selection in an existing
thread. Typing replaced that selection after a move. All ten drawer
regions matched the corresponding captures on `d7e34514c` pixel for pixel.

For the second run I selected the last letter of “Keep the last paragraph”
in the composer. I pressed Ctrl+K, typed `heron` and pressed Down. To
make the scan fail I stopped Lever, replaced “Page 4” with a single
invalid UTF-8 byte in the test store and started Lever again. The two
matching replies themselves remained intact.

| Frames | Input and visible result |
| --- | --- |
| 01–03 | The second result, “Another blue heron.”, was selected. After the restart both excerpts disappeared. The drawer said **Saved messages are unavailable. Press Enter to try again.** Enter repeated the read and left that message in place. |
| 04–06 | I restored “Page 4” while Lever was running and pressed Enter. The same second result was selected. Another Enter opened Route notes 0001 in Workshop-02 with “heron” highlighted. Alt+Left returned to the same row and query. |
| 07–09 | I repeated the failure, then restored the text while Lever was stopped. On reconnect the second row was selected again. Enter opened the same highlighted passage. |
| 10 | I pressed Alt+Left and Escape, then typed `hs`. The composer showed “Keep the last paragraphs” with the caret at the end. |

The retry message fit on one line. The query and focus stayed visible.
Each of the three failed reads produced one storage error. I used
[GPUI tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
to control a second-page error and a return while offline. Enter retried
the same query, project and page. Back left no pending open after reconnect.

## Rechecking an excerpt

I held a search behind a slow reply on the same connection. After the
scan I made either the visibility check or the message read fail by
temporarily renaming the relevant column in the test database. I tried
one project match and an entire page of 32 matches with a next page,
on both debug and release builds.

In all eight trials Lever returned an unavailable page. Opening an earlier
link returned no thread or passage. Each failed request logged one storage
error without the query, excerpt or thread ID. Restoring the column brought
back the original page and the link opened on the same connection.
The [service tests](../../lever/tests/in_process/service_in_process/history/search.rs)
also cover a failed initial scan and a successful empty page.

## Time from input to layout

I ran [the release timing check](../../lab/void/search_timing.py) twice,
with 20 samples per case in each run. These are milliseconds from input
to GPUI layout. They exclude the display's refresh. Each cell gives the
median and the 95th percentile in that order.

| Threads | Turns | Search | Run 1 | Run 2 |
| ---: | ---: | --- | ---: | ---: |
| 20 | 179 | All projects | 4.67 / 5.19 | 5.34 / 6.49 |
| 600 | 759 | All projects | 7.17 / 8.77 | 7.09 / 10.01 |
| 600 | 9,744 | All projects | 28.86 / 32.99 | 27.83 / 31.50 |
| 600 | 9,744 | One project | 16.84 / 19.62 | 15.91 / 20.03 |
| 600 | 9,744 | No match | 29.52 / 36.74 | 27.89 / 30.38 |

With 9,744 turns I sent 40 misses and then a match, followed by
a command on the same connection. Over eight trials the median acknowledgement
for Stop all took 3.27 ms. In four scripted turns the medians were
3.77 ms for Stop and 2.10 ms for an answer. Only the final query
returned a page in each burst.

## Earlier checks

- [Local search checks and timings](lever-project-search-2026-12-21.md)
- [Desktop walkthrough](lever-project-search-desktop-2026-12-21.md)
- [Matching words and longer histories](lever-project-search-passages-2026-12-21.md)
- [Stop and changes during search](lever-project-search-connection-2026-12-21.md)
- [Opening the exact words](lever-project-search-position-2026-12-21.md)
- [Returning after an interruption](lever-project-search-return-2026-12-21.md)
- [Keeping a match as results move](lever-project-search-selection-2026-12-21.md)
- [Reading a saved result through a restart](lever-project-search-reconnect-2026-12-21.md)
- [A draft after a project move](lever-project-search-draft-2026-12-21.md)
- [Back during a project move](lever-project-search-back-2026-12-21.md)
