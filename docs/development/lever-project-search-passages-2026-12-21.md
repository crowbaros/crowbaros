# Opening the matching words in saved history

I checked [#1325](https://github.com/crowbaros/crowbaros/issues/1325) on
`5c4f61dedc646517f91a42b9917b4cfca2c9603e` over
`8a73adf43755268634da084426a38e90d37e67ae` on main. I used synthetic
history, an isolated local Lever and the GPUI test window. The
[earlier checks](lever-project-search-2026-12-21.md) and
[desktop walkthrough](lever-project-search-desktop-2026-12-21.md)
cover earlier revisions.

## Where the match appears

I reproduced the missing and off-screen matches on `62b6cdee0`.
In a 360 × 760 drawer, one match in a long paragraph laid out at
y = 3,542 while the reading area ran from 80 to 630. An early match
before tool work was above the reading area. A reply with its only
match past the 64 KiB cut opened without those words.

The [GPUI checks](../../apps/shell/src/drawer/render/tests/projects/search/passages.rs)
type `blue heron`, press Enter and check the bounds of the matching
words in the rendered text. The lines fit inside the reading area in
the first prose before a tool, deep in a long paragraph, and in stopped,
failed, interrupted and working replies. For a cut reply the drawer
showed a labelled passage in the second turn of 160. The literal
`**blue heron**` also opened in a passage when Markdown hid the stars.
Alt+Left returned to the selected excerpt with the search field focused.
Escape recovered the draft and the direction of the selection.

The [service checks](../../lever/tests/in_process/service_in_process/history/search.rs)
located “Blue HERON rests” at byte 324,013 after a mixture of one- and
multi-character lowercase conversions. The passage matched the original
UTF-8 bytes. The earlier page still cut the reply at 64 KiB. Replacing
the answer invalidated the link. Wait, harness and task-result
instructions were absent from search and their replies remained eligible.

## Changes while searching

I moved, archived and deleted a thread with 76 matching replies between
the first page scan and delivery. In both scopes, with and without an
older visible match, the service returned just the remaining match or
an empty final page. It never offered another page of only stale matches.
A concurrent writer held an uncommitted update in a WAL transaction.
Search saw the prior text while the transaction was open and the new
text after commit. No harness started for these checks.

The request and Stop check used a scripted harness. While a read-only
scan held a page for delivery, I submitted 40 replacement searches
on the same connection. A scripted drawer client opened and answered
a waiting request and sent Stop. The harness received the answer and
cancellation. Only the last search returned its results.

The [drawer checks](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
kept the tenth of eleven duplicate titles selected as it moved to the
next page. Disconnecting and reconnecting repeated the scoped query
at its cursor. A busy drawer retained the selection. Ctrl+K then Escape
inside the visit preserved the first search. When the original thread
disappeared, Escape left the list usable with the keyboard. A search
from the filter returned focus there. Opening an earlier message in the
current thread requested each missing page once.

## Desktop checks

A separate desktop review used two fresh builds of
`37bae4cf074a715c8700174862a1ab5f24706524` on the same base. Each
run passed all three checks. The reviewer inspected all five numbered
frames in order for each run.

The [project search scenario](../../lab/void/README.md#review-project-search)
showed both projects for `heron` in frame 01. Tab left Workshop-01
selected in frame 02. Enter opened the older reply in frame 03 with
“heron” highlighted between the question and the following turns.
Alt+Left restored the same selected result in frame 04. Tab, Escape
and typing “ here” left the draft intact with the new text and caret
at the end in frame 05. Search and navigation started no harness and
sent no Model request.

The second run used an isolated driver with the same keys and the
small project fixture. It enabled `history=True` in the
[fixture builder](../../lab/void/scenarios/project_search.py). The only
`heron` in the older reply began at byte 126,009. In frame 03,
**Match in the saved reply** showed the word highlighted with text on
both sides and the next turn in view. Back and Escape recovered the
same selected result and draft.

## Input to visible results

I ran the [release driver](../../lab/void/README.md#measure-search-in-gpui)
twice. Each query had one warm-up and 20 measured trials per run. The
clock ran from typing the first character until the older `heron` row
or the empty result for `egret` appeared inside a 427 × 860 GPUI window.
One thread in Workshop-01 had 160 turns. In the longest history the
other 599 threads each had 16 turns. Only one additional reply, in
Workshop-02, matched globally. The driver checked the scoped result,
opened the older reply, returned to the same result and recovered
the draft. The isolated Lever log recorded zero harness starts.
The p95 is the 19th ordered sample of 20.

Times are in milliseconds. Each byte count covers saved messages and replies.

| Projects | Threads | Turns | Bytes | Search | Median | p95 | Repeat median | Repeat p95 |
| ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 2 | 20 | 179 | 3,855 | All projects | 7.05 | 8.87 | 7.25 | 7.99 |
| 2 | 20 | 179 | 3,855 | Workshop-01 | 6.31 | 6.95 | 6.36 | 7.01 |
| 2 | 20 | 179 | 3,855 | All projects, no match | 6.27 | 6.77 | 6.39 | 7.02 |
| 30 | 600 | 759 | 24,155 | All projects | 11.33 | 12.22 | 16.51 | 20.97 |
| 30 | 600 | 759 | 24,155 | Workshop-01 | 8.23 | 9.30 | 13.00 | 14.54 |
| 30 | 600 | 759 | 24,155 | All projects, no match | 10.22 | 11.96 | 12.33 | 13.57 |
| 30 | 600 | 9,744 | 9,678,451 | All projects | 65.65 | 70.03 | 68.01 | 73.88 |
| 30 | 600 | 9,744 | 9,678,451 | Workshop-01 | 32.21 | 36.35 | 34.54 | 45.80 |
| 30 | 600 | 9,744 | 9,678,451 | All projects, no match | 84.93 | 90.90 | 89.68 | 107.59 |

The base had no saved passage search. With 600 threads and 759 turns
the global median varied by 5.18 ms between runs. The largest p95
was 107.59 ms for a global miss in the longest history. These are
measurements of a new path under varying load.

## Checks and limits

The first all-features run on `37bae4cf0` with five test threads
passed 5,809 tests and timed out on two large-event cases. Both passed
unchanged when run one at a time. The first release driver stopped
before recording measurements because it compared physical bounds for
the empty state to the logical window size. The only change since
`37bae4cf0` made the test account for the window scale and check for
positive width and height.

The repeat with two test threads passed 5,811 tests across Lever,
the shell, the protocol, the terminal client, Lever Settings and
Actions. Five shell tests were marked ignored. The driver ran the
search timing test separately.

Both workspaces passed formatting and the dependency checks.
Cargo Deny reported a missing license field in `tree-sitter-graphql`.
Clippy passed for the shipping and test targets. The guardrail suite
passed 161 tests, Kani verified 20 protocol harnesses and the Python
suites passed 895 tests. The protocol examples ran against Lever.

These timings include local socket requests and GPUI layout. They
exclude physical input, compositor presentation and display latency.
The fixtures establish measurements for these queries and text sizes.
They cannot predict the size or mix of a person's history. The GPUI
checks measured line bounds and accessible names. Only the separate
desktop review covered the numbered captures. Neither check measured
motion or used a live Model or remote machine.
