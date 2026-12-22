# Keeping a follow-up while reading a match

**Checked** 2026-12-22 for [#1325](https://github.com/crowbaros/crowbaros/issues/1325)
on `c7e99eea2670d26e9645b466f71d218b0a411deb` over
`cff958fbe2599c0b468cc46c3b17f23098102b69` on main. I used disposable guests, synthetic
history and scripted harnesses. No live Model or remote machine took
part.

## A question arrives while I write

I typed “Keep the last paragraph” before the Agent asked “Which change
should I check?” The drawer left my text in the composer and showed
**Answer** above it. I selected the last letter, searched for “blue
heron” with Ctrl+K, opened a reply in another thread, then pressed
Alt+Left and Escape.

On `d34f20980` I came back to an empty answer field. I typed “hs” and
pressed Enter. The scripted harness received “hs” as the answer to
the question.

On `c7e99eea2` I came back to the follow-up with the last letter still
selected. Typing “hs” gave “Keep the last paragraphs”. Enter focused
**Answer**. It sent no prompt or answer. I clicked **Answer**, typed
“Recovery” and pressed Enter. The harness received that answer once.
My edited follow-up returned with the caret at the end.

I repeated this after clearing the follow-up and searching for an
earlier reply in the same thread. The question stayed folded at the
match. After Back and Escape I typed “Keep this note”. Enter focused
**Answer** again and sent nothing. After I answered, the note came back.

I compared the first eight captures of the cross-thread visit before
and after the fix and opened all ten for each passing run. I could
see which field had focus and could read the question and the
highlighted match. The [drawer tests](../../apps/shell/src/drawer/render/tests/projects/search/persistence.rs)
pair both destinations with both a selection and an empty draft.
They also check a project save that temporarily disables **Back**.

## Other ways back

I used the same inputs as the [earlier drawer checks](lever-project-search-request-2026-12-22.md)
with a fresh build for each visit.

- I narrowed “heron” from two projects to one, opened reply 2 of
  160 and restarted Lever. The highlight stayed in view. After
  removing one result, the other stayed unselected.
- With a command and a question waiting together, I explicitly
  chose the question, typed “Recover it” and selected the last
  three characters. Back and Escape restored the answer field
  and the selection. I typed “y”. Enter sent “Recovery” once. It
  left the command unapproved. Another Back restored “Keep my
  other draft”.
- I opened a terminal title, restarted Lever and saw **Load history**
  both times. Only choosing it started a harness. While the harness
  was held at startup, **Back** dimmed. Alt+Left and a click left
  the title open. The reply stayed visible when loading finished.
  I could search it. A second title marked for refresh still showed
  its last 64 saved turns. The harness fetched one history and
  received no new Model request.
- I replaced my project folder while visiting a different project.
  The drawer kept the command and the selected word “plan”. Enter
  sent nothing. I replaced “plan” with “draft” and reviewed the
  destination. Send became available with the command still unsent.
- I returned first to an empty Side question and then to a command
  in Side. The parent, read-only setting and text selection stayed
  in place. After I cleared the command and closed Side I saw the
  note in its parent.
- I made a saved message unreadable with the second result selected.
  The drawer hid both excerpts and offered a retry. After repair I
  opened the second result again, first with Enter and later after
  reconnecting. Each of three failed reads left one log entry.

The eight desktop runs on this revision passed 46 checks. I opened all
85 captures in order. The search, folder, Side and retry views matched
the earlier captures in the drawer. I could read the titles, highlight,
warning and retry text. I could tell when **Back** was unavailable.
The setup for these runs started scripted harnesses. Searching and
visiting the matches started none.

## Input to layout

I ran [the timing check](../../lab/void/search_timing.py) four times
with `--release`. Each cell gives the median and p95 in milliseconds
for 20 inputs, from the keystroke to layout of the result in GPUI.
Display refresh is outside the measurement. Other builds were running.
I repeated the first pair under lighter CPU contention. The spread
between runs makes these unsuitable for a claim about a speed change.

| Threads | Turns | Search | Run 1 | Run 2 | Run 3 | Run 4 |
| ---: | ---: | --- | ---: | ---: | ---: | ---: |
| 20 | 179 | All projects | 9.70 / 19.17 | 5.92 / 9.33 | 5.15 / 6.30 | 5.10 / 6.63 |
| 20 | 179 | One project | 7.53 / 8.86 | 6.06 / 12.59 | 4.33 / 5.81 | 5.10 / 5.97 |
| 20 | 179 | No match | 11.88 / 18.84 | 5.88 / 7.36 | 4.99 / 6.14 | 5.76 / 7.22 |
| 600 | 759 | All projects | 6.59 / 8.61 | 7.05 / 8.59 | 8.94 / 10.65 | 10.92 / 12.11 |
| 600 | 759 | One project | 5.26 / 5.84 | 6.34 / 8.15 | 8.01 / 10.65 | 7.91 / 9.92 |
| 600 | 759 | No match | 7.66 / 9.33 | 6.95 / 8.01 | 7.42 / 9.69 | 12.13 / 13.95 |
| 600 | 9,744 | All projects | 32.00 / 39.20 | 30.59 / 34.73 | 32.83 / 36.87 | 52.83 / 71.15 |
| 600 | 9,744 | One project | 16.67 / 28.90 | 19.02 / 24.27 | 19.56 / 24.30 | 32.31 / 38.89 |
| 600 | 9,744 | No match | 35.69 / 54.80 | 36.19 / 43.17 | 33.19 / 40.07 | 40.67 / 48.62 |

The longest history held 9,678,451 bytes of messages in 30 projects.
I sent 40 misses at one-millisecond intervals followed by “heron”.
Five milliseconds later, over the same connection, I sent a control
request. In eight idle trials **Stop all** took a median of 1.88 ms
to acknowledge. Each final search returned the two expected matches.
No harness started.

During four scripted turns I repeated the burst before answering
a request and again before sending **Stop**. The median time to
acknowledge was 0.61 ms for an answer and 2.19 ms for **Stop**.
Each answer produced the scripted reply and each turn stopped.
Moving, archiving and deleting matches while a reader was paused
left no stale excerpts. A page of 32 stale links yielded the next
visible match. I opened it and checked the text.

Explicitly choosing **Load history** uses the regular import path.
With an 850 ms scripted delay in three trials, **Stop all** on the
importing connection waited 841–843 ms. On a second connection
status took 0.93–1.23 ms.

Opening a result in a second search replaces the first visit. Opening
a waiting request from a match also ends the visit. Leaving this way can
discard an unsaved command or an empty Side question. Ordinary drafts
stay saved.
