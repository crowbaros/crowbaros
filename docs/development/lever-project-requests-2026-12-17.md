# Reaching a request in a folded project

I followed the [first milestone walkthrough](lever-project-issues.md#first-milestone-walkthrough)
with a local scripted Model. The drawer and history checks ran on
`36da4ebd5` over `063150e34` on main. I built a fresh image for each
check, used one 1280 × 960 display in Dark and reviewed the numbered
captures in order.

## From a fresh desktop to four separate threads

The [drawer check](../../lab/void/README.md#review-a-drawer-change)
passed 100 checks. I reviewed 42 captures.

- **01–01f**. With no harness, the drawer offered Lever Settings. I
  opened the CrowbarOS repository and a plain Manuscript folder, added
  a second root and opened an alias. The files and alias stayed intact.
  The alias led back to the same project. Two folders called Manuscript
  had separate paths. A new folder appeared only after confirmation.
- **01f1–01g**. I cancelled a local clone, tried an occupied destination
  and saw a failed clone leave no project or staging folder. After a
  successful retry and a Lever restart all five projects kept their
  identities. The folder work started no harness or thread.
- **02–10a**. An ordinary question went to the home folder. The drawer
  kept both draft lines while hidden. Reopening the answer sent nothing.
  Starting a draft in the clone created no thread.
- **11–18**. I used the folded heading’s **+** to start in CrowbarOS,
  selected Spare One with High effort and moved the draft to Manuscript.
  The incompatible Model and a missing folder each gave a reason to
  stop. Both refusals kept the text. No message reached another folder.
  Back in CrowbarOS the first turn kept working while three more
  finished. The scripted Model received four distinct messages, once
  each, in the repository. I used both the pointer and Down and Enter
  in the list. The heading kept activity visible when folded.
  Unfolding revealed a one-line row with separate Stop and details
  controls. Details showed the folder, Model and effort. Two terminal
  starts kept their exact working folders. Only the one under the
  repository’s `src/ui` belonged to CrowbarOS.

## Two requests with the same harness call ID

In **19–28** I hid the drawer and left the keyboard in the terminal.
Two threads in different projects asked to run the same command with
the same scripted call ID. The terminal kept focus.
Opening the list showed **2 waiting** above the
list and one request beside each folded heading. The chooser showed
the owner of each request. I chose Manuscript and allowed it once.
Only that thread got the command result.

Back returned to the draft and accepted the next letter. Ctrl+Shift+L
opened the sole remaining request in CrowbarOS directly. Alt+Left
returned to the draft. With two requests again, I withdrew the
highlighted one. The chooser kept focus and showed **No longer waiting**.
Enter opened nothing. Escape returned to **Keep these notes here too**.
I stopped a thread from the list and closed the drawer. The terminal
regained focus.

## History and recovery

The [history check](../../lab/void/README.md#review-project-history)
passed 29 checks with four captures. The person could see five threads.
Two home questions each saw only their own history. A project thread
could read its sibling. A link from the Model gave no access across
projects. Only the selected line beginning **A blue heron** reached
the other project. Ambiguous ownership blocked a read until the person
chose the project. Archive and deletion each made the old link
unavailable.

The [draft recovery check](../../lab/void/README.md#review-draft-recovery)
passed 24 checks on `425745c24` over `f04e1c76a`. I reviewed the nine
numbered captures and both views of the quote area. The fixture used
two drafts in Manuscript and a third at home. A quote, document and
separate Model, harness and effort choices stayed with their owners
through restart, pop-out, docking and offline edits. When I interrupted
delivery before the first turn, the draft stayed editable. Disconnects
just before and after acknowledgement each left one thread and one
prompt. No Share came back.

## Reading position, keyboard and layout

The [project gallery](../../lab/void/README.md#review-the-project-list-in-both-themes)
ran on a headless Wayland display. I inspected the folded and expanded
list, details, chooser and draft in Dark and Light at each width.
The 360-pixel drawer showed one view at a time. At 760 pixels the
list and thread appeared together. The separate 1,024 × 760 window
kept both in reach. Across 30 captures the long titles shortened in
the row and wrapped in details. The path distinguished the Writing
and Archive copies of Manuscript. The highlighted choice stood out
in both themes. After Escape and keyboard navigation, the first
period appeared at the end of the restored text.

I also reviewed the same 30 frames with all six drawer font sizes
from META through HEADING raised by two pixels in a temporary gallery
build. The controls and line heights stayed at their usual sizes.
The longer rows shortened sooner. Details and both choices wrapped
without clipping. The waiting counts, Stop, **+** and focus outlines
stayed visible. This exercise used a local fixture. The shipping
drawer has no separate setting for larger text.

The [GPUI tests](../../apps/shell/src/drawer/render/tests/projects.rs)
checked the accessible button names, separate bounds for folding and
starting, Ctrl+Shift+N, keyboard access to details and Stop, and counts
outside the filter or visible page. Back restored an unsent message
and its passage within one pixel of the original 431-pixel scroll
offset. A restored list kept the selected control in view.

## Input to visible result

I used [the timing fixture](../../lab/void/project-timing.md) in fresh
guests on one host. The baseline was `6aa272b40`, the timing driver on
the flat list over `d311a105e` on main. The candidate was `36da4ebd5`.
Both had identical synthetic folders, titles, times and completed turns
at each size. I compared the trace files with `project_timing.py compare`
and a repeat at each size. No idle navigation started another harness or
sent a Model request.

Each input has eight trials after one warm-up. Each pair gives the
median and p95 in milliseconds. For eight trials p95 is the slowest.
Sampling gaps pool the display reads for the inputs in each run.
The two small headings fit on screen, so I skipped the wheel step in
all small runs. I sampled the display until it matched the expected
pixels, then checked focus, controls and content outside the timed
interval. I inspected every numbered capture.

### 2 folders, 20 threads

| Input | Baseline | Repeated baseline | Spread | Folded |
| --- | --- | --- | --- | --- |
| Open list | 19.34 / 27.32 | 23.54 / 26.67 | 4.20 / 0.65 | 20.96 / 23.74 |
| New home draft | 20.34 / 23.06 | 22.66 / 28.62 | 2.32 / 5.56 | 21.65 / 23.84 |
| First letter | 21.27 / 25.55 | 24.10 / 29.70 | 2.83 / 4.15 | 23.55 / 27.01 |
| Sampling gap | 6.61 / 9.59 | 7.63 / 10.54 | 1.02 / 0.95 | 7.45 / 10.21 |

### 30 folders, 600 threads

| Input | Baseline | Repeated baseline | Spread | Folded | Repeated folded |
| --- | --- | --- | --- | --- | --- |
| Open list | 103.64 / 130.78 | 83.92 / 112.42 | 19.72 / 18.36 | 23.33 / 58.78 | 20.24 / 23.21 |
| One wheel step | 76.91 / 120.25 | 54.87 / 63.61 | 22.04 / 56.64 | 22.98 / 26.22 | 18.49 / 21.92 |
| New home draft | 38.26 / 60.33 | 24.14 / 31.17 | 14.12 / 29.16 | 23.49 / 27.64 | 19.92 / 22.04 |
| First letter | 25.51 / 32.87 | 21.83 / 24.70 | 3.68 / 8.17 | 23.60 / 87.19 | 20.45 / 23.54 |
| Sampling gap | 6.85 / 9.78 | 5.57 / 7.42 | 1.28 / 2.36 | 7.88 / 19.20 | 6.43 / 9.08 |

The spread column is the absolute difference between the two baseline
runs. For the small comparison I used the two runs with similar sampling
gaps. An earlier small baseline during a busy period measured 43.99 /
63.18 for opening the list, 29.74 / 60.01 for a new draft and 38.82 /
66.41 for typing. Its sampling gap was 10.12 / 20.84. Small differences
fall inside the variation between runs or the time between display
samples.

In both large runs, the folded list opened and scrolled in less time
at the median than either flat list. The first folded run had one
87.19 ms first letter. The slowest first letter on repeat took
23.54 ms. All letters appeared. I cannot attribute the outlier to the
drawer or the guest from these samples. I draw no conclusion about
typing or the time to focus a home draft.

### Project and request paths

A local extension to the timing driver took a warm-up and eight samples
per input on the candidate. These paths have no flat-list counterpart.
Right and Left expanded and folded Workshop-01. Down and Enter started
a draft there. I typed `m`, cleared it and used the second **+** for
Workshop-02. I verified the destination and first letter.

Next I started one scripted request each in the first and last project
and kept a third thread working. Ctrl+Shift+L opened the chooser.
Enter opened the highlighted request. Alt+Left returned to the home
draft containing `m`. Both requests and the working thread remained
active throughout the samples.

| Input | 20 threads | 600 threads | 600 threads repeated |
| --- | --- | --- | --- |
| Expand the first heading | 27.62 / 54.17 | 30.73 / 38.15 | 18.63 / 19.60 |
| Fold it | 29.38 / 35.89 | 27.42 / 32.90 | 18.55 / 23.75 |
| Open a draft from **+** | 29.00 / 43.27 | 26.02 / 32.50 | 18.15 / 22.45 |
| First letter in the project draft | 29.27 / 45.42 | 25.36 / 34.98 | 19.32 / 23.62 |
| Start in the second project | 29.34 / 33.26 | 23.60 / 70.24 | 17.73 / 20.60 |
| Sampling gap for these five inputs | 7.70 / 11.72 | 8.55 / 12.05 | 6.11 / 8.32 |
| Open the chooser | 24.38 / 29.55 | 20.10 / 25.30 | 20.74 / 22.78 |
| Open the highlighted request | 23.12 / 27.87 | 20.89 / 25.18 | 21.34 / 24.74 |
| Return to the draft | 24.31 / 27.38 | 22.93 / 25.43 | 22.59 / 39.04 |
| Sampling gap for these three inputs | 7.74 / 10.34 | 7.07 / 10.06 | 7.14 / 9.81 |

In captures **10–14** the chooser identified both projects. With
600 threads, Workshop-30 was below the visible list and still counted.
I typed `n` after Back and saw **mn**. The list showed **2 waiting**
and **1 working**. Stop on the working row left both requests waiting
and no thread working.

These runs cover one wheel step and the first matching sampled frame.
They leave sustained scrolling, finding a passage with search, motion,
a screen reader, multiple displays, physical hardware and live inference
unmeasured.
