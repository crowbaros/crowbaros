# Finding a terminal thread before its messages arrive

**Checked** 2026-12-21 on `7c99194253a325a89bc3f0c16c519ed7bef6b6bb` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main for
[#1325](https://github.com/crowbaros/crowbaros/issues/1325).

## Opening a title from a new thread

I used three fresh builds in disposable guests with synthetic history
and a scripted local Model. I checked all 31 drawer captures in order.
The desktop logs recorded seven passes for terminal history, four for
[project search](../../lab/void/scenarios/project_search.py) and four
for a failed read. No live Model or remote machine took part.

I started a thread named “Terminal journal” in OpenCode at the terminal.
It appeared once in the drawer with no saved messages. In a new thread
in a project, I typed `/review Check the migration plan`, selected “plan”,
pressed Ctrl+K and searched for “journal”. Clicking the title offered
**Load history**. That choice stayed visible after I restarted Lever.
Neither opening the title nor reconnecting started a harness.

Clicking **Load history** started the harness once. I saw the prompt
and reply about a heron colony. The Model received no further request.
Alt+Left returned to “journal”. I pressed Escape and typed “draft”.
Only “plan” changed. Searching for “colony” found both messages.

I also marked a synthetic thread of 160 turns as due for a refresh.
I searched for “notes 0000” and pressed Enter on its title. The drawer
read turns 97 through 160 and showed **Load history** above the saved
replies. I checked that the visible controls included it. The latest
replies and the choice were readable together. I went back to my
command without loading any more messages.

## Returning to a passage

Searching for “heron” found both projects. Tab narrowed the results to
one project. The highlight on reply 2 of 160 stayed in place across a
restart. After I removed that result, Back left the other match unselected.
Escape returned me to the draft. I then searched from an existing thread,
returned to that thread and moved it while Lever was stopped. After the
restart I typed over the selected letter in its new project.

In the third guest I selected the second match and made a stored reply
unreadable. Both excerpts disappeared. Pressing Enter while the read
still failed left them hidden. After repair, Enter restored the second
selection. A separate restart and repair did the same. Both times I
opened the highlighted reply and returned to the same result. The log
showed one error per failed read, three in all. Only the setup probe
started a harness in either of these two guests.

## Reading pending history

I tested the service from `7b2df036a` with scripted harnesses.
The service code is identical on `7c9919425`. I listed a new
OpenCode session with no saved turns, let the first import fail and
retried from one, four and eight connections. I held each successful
import for 850 ms. During the wait I opened the saved title four times
and searched for the reply. No reply appeared until the import finished.
Each group of readers shared one successful load and sent no prompt.
I made 20 status requests per trial. The slowest took 1.29 ms. After a
restart the saved reply opened without starting the harness.

I also used a scripted Codex session that had a partial reply. A completed
reply with the same timestamp made an update available. When the read
failed I could still open the two saved turns, including the partial
reply. After restart the next load replaced that reply with the completed
one. I held a later read open while searching the first two replies.
I could find both. With one reader and again with eight, Lever fetched
two pages once. I could find the third reply after the load and after
another restart. No prompt or new turn went to Codex.

These checks cover the first import for OpenCode and later updates for
Codex. A title can only offer an update the harness reports. A passage
opens at the match in the saved record.

## Time from input to layout

I ran [the release check](../../lab/void/search_timing.py) twice on `7c9919425`.
Each cell gives the median and 95th percentile in milliseconds across
20 samples. The clock stops at GPUI layout, before display refresh.

| Threads | Turns | Search | Run 1 | Run 2 |
| ---: | ---: | --- | ---: | ---: |
| 20 | 179 | All projects | 4.06 / 5.00 | 4.93 / 6.17 |
| 600 | 759 | All projects | 6.34 / 8.41 | 6.83 / 8.75 |
| 600 | 9,744 | All projects | 23.99 / 24.91 | 25.12 / 26.36 |
| 600 | 9,744 | One project | 12.31 / 13.59 | 12.40 / 13.41 |
| 600 | 9,744 | No match | 23.01 / 24.27 | 24.13 / 25.24 |

On the largest fixture I used the same service build as in the import
checks. Each of eight bursts sent 40 misses and one match on a single
connection. Only the last search returned a page.
Median times were 1.82 ms for status, 1.84 ms for Stop all and 22.13 ms
for the page. In four scripted turns, the medians for acknowledging an
answer and Stop were 0.70 ms and 0.99 ms. In six trials with a paused
reader, 72 status requests took at most 0.56 ms. After that reader
left, a new search returned a page within 16 ms.

See also [retrying a failed read and returning to a moved draft](lever-project-search-retry-2026-12-21.md)
and the [earlier search checks](lever-project-search-retry-2026-12-21.md#earlier-checks).
