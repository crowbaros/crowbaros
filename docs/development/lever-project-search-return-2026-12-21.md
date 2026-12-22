# Finding a moved thread and returning after an interruption

**Checked** 2026-12-21 on `db5912a3c2ebf3ac76d6ca716efac72b63d4e530` over
`9048d31d0b2f0286ee3dcf4972e5409aac40c8bd` on main.

## Back to results

I ran [the project search check](../../lab/void/scenarios/project_search.py)
for [#1325](https://github.com/crowbaros/crowbaros/issues/1325) and two
variations. Each used a fresh build and a disposable guest. I opened
all 31 captures in order. The three runs passed 3, 8 and 3 checks
respectively. Search, opening a match and returning started no harness
or Model request. The fixtures used only local, scripted data.

In the five standard captures, Ctrl+K found `heron` in two projects.
Tab kept one result. Enter showed the highlighted word in reply 2 of
160, in context. Alt+Left restored focus to the query and selected the
same result. Tab widened the search. After Escape I could type at the
end of “Keep the last paragraph”.

I repeated the [long passage check](lever-project-search-position-2026-12-21.md)
with `blue heron`. I archived the first thread while reading its
match and deleted the second while reading the other. I used a second
client to move, archive and delete.

| Frames | What I saw |
| --- | --- |
| 01–04 | Both matches appeared, then one in the current project. The drawer labelled the saved reply and highlighted the words at byte 126,004. Back restored the scope, selection and draft. |
| 05–06a | Moving the thread cleared the result in the first project. Tab showed both results in the second project. Enter opened the moved reply there. |
| 06b–07a | Archiving the thread opened the thread list. Its Back button restored the search field. The remaining excerpt had no selection and Enter left it closed. |
| 07b–08 | Down selected the other result. Enter showed **Match in the saved reply** and highlighted the literal words at byte 5,829, after “Second”. Earlier in the same reply Markdown displayed the same words. |
| 08a–10 | Deleting that thread opened the list. Alt+Left returned to the query with no excerpts. Escape restored the draft and I typed “ here”. |

The list kept Back at the top left. The search field, feedback,
highlights and passage labels fit. The [drawer tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
also remove the visited thread after Back has begun and check the
original draft's text selection.

## Reconnecting

I stopped and restarted Lever twice during the third run. I inspected
eleven captures.

- With the project search open, the excerpt disappeared and the drawer
  said “Saved messages are unavailable on this machine.” The query and
  draft stayed put. The selected result returned without typing.
- I opened the result, then opened Ctrl+K again and typed `another blue`.
  The second search showed only the other project's reply. After the
  second interruption it showed the same unavailable message, then
  restored the same result.
- Escape returned to the first highlighted passage. Alt+Left restored
  the first project search, including its query and selected excerpt.
  Escape returned focus to the original draft.

The drawer tests deliver both connection events before another frame
can render. The replacement request keeps the project and page cursor.
A late response to the interrupted request cannot replace it.

## When a turn makes a project

I sent two turns through a scripted OpenCode harness. The first saved
“The orchard at noon.” The second called `make_project`. I approved
the request once and kept the second turn working in the new project.
I searched for `orchard at noon` over the drawer connection.

With the service used for the [earlier check](lever-project-search-position-2026-12-21.md),
the thread opened through `resume` but neither search returned a match
in four trials. Opening by title and by passage both failed. In eight
trials on this revision, the global and project searches each returned
the same one match. Both the passage and the title opened. The link to
the old location failed during the turn and after Stop. The new link
still opened after Stop. The [service test](../../lever/tests/in_process/service_in_process/history/search.rs)
also checks that the Agent's old session still cannot list history.

## Requests on the drawer connection

I repeated the [socket checks](lever-project-search-connection-2026-12-21.md)
on the optimized Lever built for the desktop check. On one connection,
40 misses and a final match preceded each request. Times are in
milliseconds, measured from sending the request to its acknowledgement.

| Request | Trials | Median | Maximum |
| --- | ---: | ---: | ---: |
| Status | 8 | 1.20 | 1.60 |
| Stop all | 8 | 1.22 | 1.62 |
| Answer a prompt | 4 | 0.37 | 0.41 |
| Stop the active turn | 4 | 0.84 | 1.13 |

Each burst returned its final match. Only the four scripted prompts
reached the harness. With a second connection all 20 pairs of control
responses arrived before the final matches.

Moving, archiving and deleting a match during a delayed reply left no
stale excerpt or usable old link. A whole page of archived matches gave
way to the next visible one. A slow reader and one that closed its
sending side got only current matches. All four search slots became
available when the readers disconnected.

Across 40 pages of generated UTF-8 text I checked 1,280 positions
and excerpts and opened 168 passages, including matches beyond
byte 190,000.

## Timing

I ran [the optimized timing check](../../lab/void/search_timing.py) four
times. Each size and scope had one warm-up and 20 samples per run.
The clock ran from input until GPUI laid out the visible match or
the empty state. It excludes compositor presentation and display time.
Each cell gives the median and p95 in milliseconds.

| Fixture and search | Run 1 | Run 2 | Run 3 | Run 4 |
| --- | ---: | ---: | ---: | ---: |
| 20 threads, all projects | 13.33 / 46.20 | 12.00 / 16.36 | 4.18 / 5.23 | 4.07 / 4.72 |
| 20 threads, one project | 13.68 / 22.20 | 11.49 / 15.75 | 3.84 / 4.46 | 3.84 / 4.43 |
| 20 threads, absent word | 15.02 / 22.32 | 12.90 / 21.80 | 4.04 / 5.08 | 4.13 / 4.39 |
| 600 threads, all projects | 16.31 / 25.07 | 20.04 / 29.30 | 5.27 / 5.90 | 6.61 / 7.65 |
| 600 threads, one project | 14.62 / 29.01 | 13.00 / 27.73 | 4.41 / 4.87 | 5.32 / 6.79 |
| 600 threads, absent word | 15.75 / 35.19 | 16.73 / 45.41 | 5.52 / 5.75 | 6.22 / 8.26 |
| 600 threads with long history, all projects | 68.90 / 115.58 | 75.00 / 211.34 | 23.16 / 25.06 | 22.58 / 24.02 |
| 600 threads with long history, one project | 31.97 / 47.74 | 36.69 / 68.50 | 10.59 / 11.37 | 10.77 / 11.50 |
| 600 threads with long history, absent word | 56.28 / 69.62 | 94.48 / 141.72 | 23.34 / 25.25 | 24.06 / 25.33 |

The small store had 179 turns in two projects. The 600 threads spanned
30 projects, with 759 turns in the shorter history and 9,744 in the
longer one. Runs 1 and 2 overlapped a desktop check and other tests.
The slowest global search in run 2 took 427.48 ms. I repeated the same
workload on the same binaries after the desktop check ended. The
variation across runs limits what these timings can predict.
