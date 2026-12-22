# Returning to an answer in progress

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `ade79f5789a1fc77d17be5b64d8c5698af748644` over
`4dc1d3c242ad4a76e9543a1566ccc114e15362ff` on main.
I ran five fresh desktops with scripted sessions and inspected
all 40 numbered captures in order. All 43 checks passed. No live
Model took part.

## A question and a separate draft

I typed “Keep the last paragraph” while the Agent was working.
When “Which change?” arrived, I opened **Answer**, typed “Tomorrow”
and pressed Shift+Left to select the last letter. I pressed Ctrl+K,
typed “blue heron” and pressed Enter. The matching words were
highlighted in a finished thread. Alt+Left took me back to the
selected excerpt. I pressed Escape.

- With the question still waiting, I saw the final “w” selected
  again. Typing “w morning” replaced that letter. Enter sent
  “Tomorrow morning” once, to the original question. The draft
  came back intact.
- In a second run, another client had stopped the original turn
  while the match was open. The draft had no caret. Enter left
  it intact, with one turn, no answer and no new prompt. Tab
  put the ring on **Threads**.

Opening the passage and returning started no harness. Stopping
the turn can start a [job to write its title](lever-project-search-withdrawal-2026-12-22.md#checking-what-started).

On `24d464323` I ran the withdrawal case and inspected its seven
captures. The draft had a caret when I returned. Enter sent
“Keep the last paragraph” as a second turn and started the harness.

## Stop and the list of threads

I repeated the visit from **Stop** with the same draft. When the
original reply was still running, the ring came back to **Stop**.
Enter interrupted the turn once. In another run I stopped it from
a second client during the visit. Enter did nothing on return.
Both runs kept the draft. The text and controls fit in the drawer.

Three Shell tests failed on `24d464323` and passed on the checked
revision. They exercise the answer field, the parent's **Stop all**
and the buttons in the thread list. A replacement or newly attached
child must not receive a stop intended for earlier work. A button
that stays on screen during an ordinary update keeps its focus.

## An older reply

I searched for “heron” with Ctrl+K and used Tab to narrow the two
projects to one. I opened reply 2 of 160. The highlight stayed
on the same words after a Lever restart. Alt+Left selected the same
excerpt. When that result disappeared the other one stayed
unselected. After a move, I returned to the original draft with
its selection intact. No search or visit started a harness.

## Input to layout

I ran [the timing check](../../lab/void/search_timing.py) four times
with `--release`. Each run used 20 inputs in each row, 720 inputs in
all. Times are milliseconds from keystroke to GPUI layout. The ranges
show the lowest and highest per-run median and p95. The last column
is the slowest input across all four runs. Other work ran during the
checks and the load varied. Display refresh is outside the measurement.

| Threads | Turns | Search | Median | p95 | Maximum |
| ---: | ---: | --- | ---: | ---: | ---: |
| 20 | 179 | All projects | 4.59–5.98 | 5.36–7.34 | 8.04 |
| 20 | 179 | One project | 4.22–5.46 | 5.13–10.49 | 11.47 |
| 20 | 179 | No match | 4.04–6.62 | 5.81–8.92 | 9.34 |
| 600 | 759 | All projects | 5.96–10.92 | 7.42–15.79 | 17.39 |
| 600 | 759 | One project | 5.12–9.34 | 6.06–12.45 | 14.11 |
| 600 | 759 | No match | 6.32–12.80 | 7.47–16.82 | 23.41 |
| 600 | 9,744 | All projects | 27.06–37.44 | 29.20–50.00 | 50.25 |
| 600 | 9,744 | One project | 12.83–17.24 | 16.37–24.29 | 24.36 |
| 600 | 9,744 | No match | 24.90–40.49 | 28.03–53.35 | 60.69 |

The small history used two projects. Both larger histories used
30 projects. The longest held 9,678,451 bytes of messages.
[Earlier checks](lever-project-search-focus-2026-12-22.md#input-to-layout)
also measured Stop and answers during a burst of searches.
