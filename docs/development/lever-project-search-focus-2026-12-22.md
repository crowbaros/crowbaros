# Returning to the Answer button after a search

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `550ebe0697075e0519546905f674c9766eccbd3c` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. I used disposable guests and
scripted sessions. No live Model or remote machine took part.

## A question has keyboard focus

I typed “Keep the last paragraph” while the Agent was working. When
“Which change should I check?” arrived, I pressed Enter. A focus ring
appeared around **Answer** above my draft. I pressed Ctrl+K, typed
“blue heron” and opened the matching reply in another thread.
Alt+Left took me back to the selected result. I pressed Escape.

On `5534cecea` the ring disappeared and Enter did nothing. The
question and my text were still there. I checked all seven captures
from that run. On `550ebe069` the ring returned to **Answer**.
Enter opened an empty answer field with the caret at the start.
It sent nothing. I typed “Recovery” and pressed Enter. The scripted
harness received that answer once. My follow-up came back with the
caret at the end. I compared the matching frames and checked the
answer and restored draft in the last two captures.

The [drawer tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
also cover a changed or withdrawn question, **Review request** and
a second private field. A private field gets focus back empty. If
its request goes away, the drawer keeps stray keystrokes out of the
composer and away from other requests. I checked these cases in GPUI.

## Other visits

I repeated the [eight other desktop runs](lever-project-search-follow-up-2026-12-22.md)
with a fresh build each time. These passed all 46 checks. Together
with the focus check, that made 53 checks in nine runs. I opened all
94 captures in order and compared the matching views.

- In a different thread and in the same thread, I returned to a
  folded question. Typing edited my selected letter or filled the
  empty follow-up. Enter focused **Answer** and sent nothing.
- With a command and a question waiting, I chose the question.
  My answer and selection came back. Enter sent the edited answer
  once and left the command unapproved.
- I narrowed “heron” from two projects to one and opened reply 2 of
  160. Restarting Lever kept the highlight. When the result was
  removed, the other one stayed unselected. A moved original thread
  reopened with my draft and selection.
- With a message unreadable, I saw a retry prompt and no excerpts.
  After repair, Enter and reconnect each restored the second result.
- A terminal title opened and reconnected without starting a harness.
  During an explicit **Load history**, **Back** dimmed. Alt+Left and
  a click kept the title in front. I could read the saved replies
  on a second title marked for refresh.
- Replacing a project folder kept the command and selected word in
  the draft. Enter sent nothing. After editing and reviewing the
  destination I saw Send become available. Both an empty Side question
  and one with an unsent command kept their parent and read-only
  setting.

The selected text, focus rings, retry message and warnings were
legible. The focus check and these visits started no harness through
search. The setup and the explicit history import used scripted
harnesses.

## Input to layout

I ran [the timing check](../../lab/void/search_timing.py) four times
with `--release`. Each cell is the median and p95 for 20 inputs in
milliseconds from keystroke to GPUI layout. Display refresh is outside
the measurement. Other builds ran during these trials and the load
varied.

| Threads | Turns | Search | Run 1 | Run 2 | Run 3 | Run 4 |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 20 | 179 | All projects | 5.94 / 7.49 | 11.59 / 22.68 | 4.79 / 5.60 | 13.83 / 27.09 |
| 20 | 179 | One project | 7.67 / 10.54 | 11.45 / 15.24 | 5.71 / 7.42 | 14.83 / 33.79 |
| 20 | 179 | No match | 5.86 / 7.14 | 10.92 / 18.66 | 4.47 / 5.67 | 13.81 / 32.95 |
| 600 | 759 | All projects | 11.65 / 16.48 | 12.88 / 15.91 | 10.09 / 13.44 | 12.15 / 22.20 |
| 600 | 759 | One project | 9.33 / 17.29 | 10.30 / 14.29 | 8.58 / 10.05 | 9.00 / 13.05 |
| 600 | 759 | No match | 12.60 / 20.27 | 10.48 / 13.26 | 10.73 / 12.57 | 12.93 / 17.09 |
| 600 | 9,744 | All projects | 47.00 / 51.33 | 41.94 / 48.22 | 52.85 / 60.37 | 48.18 / 63.49 |
| 600 | 9,744 | One project | 29.63 / 43.81 | 22.85 / 33.95 | 29.39 / 47.05 | 20.33 / 23.79 |
| 600 | 9,744 | No match | 45.46 / 52.54 | 46.98 / 55.16 | 49.45 / 57.37 | 50.51 / 59.16 |

The longest history held 9,678,451 bytes of messages in 30 projects.
On one connection I sent 40 misses a millisecond apart, searched for
“heron” and sent a control request five milliseconds later. In eight
idle trials the median acknowledgement for **Stop all** took 1.67 ms.
Each final result contained the two expected matches. No harness
started. In four scripted turns I repeated the burst before an answer
and again before **Stop**. The median acknowledgement took 0.48 ms
for the answer and 1.05 ms for **Stop**. Each answer produced the
expected reply and each turn stopped.

I moved, archived and deleted results while a read was paused.
No stale excerpt came back. When a full page of 32 links became
stale, the next valid passage opened. Explicitly choosing **Load
history** uses the regular import path. In three runs with an 850 ms
scripted delay, **Stop all** on that connection waited 840–841 ms.
Status on a second connection took 0.82–1.01 ms.
