# Finding a saved message and returning to search

I checked [#1325](https://github.com/crowbaros/crowbaros/issues/1325) on
`4ffdd188387edeb41a19b819680e5b7ba348486e` over
`38de2f5c4d6b212fe687b05c84327408bcc5b126` on main.
These were local scripted checks with synthetic data.

## Reading a match

In the [GPUI drawer](../../apps/shell/src/drawer/render/tests/projects/search.rs)
I pressed End and Shift+Left twice in the draft “Keep the last paragraph”,
then Ctrl+K and typed `blue heron`. The results included both Books
and Routes. Tab limited the results to Books. The scope button showed
both again. The selected row's accessible name included the excerpt,
the long Manuscript title, the project and its folder.

Enter and a click each reached the second reply in a 160-turn thread.
The first page started at turn 97. The drawer read back through turn 33
to turn 1. The reply's text bounds were inside the reading area.
**Back to results** and Alt+Left returned to the same selected result
with the search field focused. Escape restored the project, draft,
focus and selection. I repeated the return from the same thread, a
different thread and the list. The list kept its keyboard row.

I ran the older reply check in Light and Dark at text size 20. The
pinned widths were 360, 760 and 1,023 pixels. Separate windows used
759 and 1,024 pixels. Duplicate project names showed different folders.
Duplicate titles kept their numbers as activity changed their order.
A title with a 150-byte shared prefix matched only the row with the
chosen final character. Two identical follow-ups in a long answer
had distinct numbers. Selecting the second put it in view and Back
returned to that result.

At 360 × 420, Down reached **More messages** and Enter loaded the next
page. The search field still accepted a replacement query. Ctrl+K,
`fork` and Enter also reached the existing Fork command.

## Scope, access and activity

The project folder search found Books by a second folder. Selecting
Books focused the project. A Side thread in Routes appeared in the
global search and stayed out of the scoped results. Removing the
project left the scope unavailable until Tab. An empty page showed
“No matches on this machine”. An unavailable store showed “Saved
messages are unavailable on this machine.”

The [service checks](../../lever/tests/in_process/service_in_process/history/search.rs)
searched messages, replies and follow-ups, including completed work,
Side threads and work outside a project. Paging found all 480 matches
once in order. Looking up an older reply in a thread marked for history
import neither started nor called the harness. Other sockets could not
search or follow drawer links. The Agent's history checks ran separately.
The [protocol examples](../../lever/README.md#search-history-and-open-history)
ran against the surface socket. Lever accepted 512 UTF-8 bytes and
rejected 513 for one- through four-byte characters.

I moved, archived and deleted a matching thread in separate runs after
its scan completed but before delivery. Lever withheld the excerpt
and rejected both thread and message links. In the drawer, changes
removed the excerpt and a late reply could not redirect Enter to
another row or replace the draft.

With a search pending, the waiting count and Ctrl+Shift+L both reached
the waiting request. **Stop all** sent the stop command. In Lever,
40 searches on one connection shared one worker. A request opened,
the scripted harness received its answer and Stop, and the last search
returned results.

## Input to visible result

I ran [the optimized GPUI check](../../lab/void/README.md#measure-search-in-gpui)
twice with a fresh local Lever store per size. Each run used 2 projects
and 20 threads, then 30 projects and 600 threads. In both sizes the
second reply in a 160-turn thread said “The blue heron rests by the
water.” A thread in Workshop-02 had one other matching reply,
“Another blue heron.” The check required both full excerpts in the
global results. A [store test](../../lever/src/store/threads/search.rs)
reproduced “…nother blue heron.” on `091e31495`. The correction
kept the full short reply and bounded longer excerpts across 30,492
combinations of character widths and surrounding text lengths.

After one warm-up per scope, the clock ran from the first simulated key
in `heron` until the older reply's result fit inside a 427 × 860 window.
Each sample checked focus, the excerpt, title and project. All projects
showed both results. Workshop-01 showed only its own. Opening the older
reply, going Back and closing search preserved the draft. The Lever log
showed zero harness starts.

| Projects | Threads | Scope | Samples per run | Median | p95 | Repeat median | Repeat p95 |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 2 | 20 | All projects | 20 | 9.25 | 10.08 | 7.03 | 8.21 |
| 2 | 20 | Workshop-01 | 20 | 7.76 | 10.02 | 5.91 | 6.26 |
| 30 | 600 | All projects | 20 | 11.66 | 14.95 | 9.99 | 11.16 |
| 30 | 600 | Workshop-01 | 20 | 9.64 | 11.35 | 9.32 | 11.11 |

Times are milliseconds. The p95 is the 19th ordered sample of 20.
The base revision had no passage search. These measurements include
GPUI layout, socket traffic and the local database.

In two preliminary runs on `e733bc610`, the small scoped p95 varied
from 16.01 to 169.58 ms during concurrent builds. The numbers above
describe these fixtures and runs only.

## Repeating the checks

Run the [GPUI timing driver](../../lab/void/search_timing.py) with
`lab/void/search_timing.py --release --output .lab/search.json`.
Use a different output name for the repeat. It reports each duration
in microseconds and the summaries in milliseconds. The release profile
builds both Lever and the shell test binary.

The all-features crate run passed 5,774 tests across Lever, the
shell, the protocol, the terminal client, Lever Settings and Actions.
Five shell tests were marked ignored. The timing driver ran the search
test separately. All 161 guardrail tests and all 20 protocol proofs
passed. Eight review fixtures initially detected an existing workspace
boundary. All passed under an isolated temporary directory.

## Limits

The GPUI checks cover layout bounds and the accessibility tree. They
do not measure compositor presentation, physical display latency,
contrast or motion. The [five-frame desktop scenario](../../lab/void/README.md#review-project-search)
was outside this check. No live Model or remote machine took part.
The drawer identifies the search as local. No remote work was
available to test.
