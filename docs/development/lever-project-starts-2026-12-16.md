# Starting a thread from a folded project

[Delivery 1b](https://github.com/crowbaros/crowbaros/issues/1320) · [First milestone](lever-project-issues.md#first-milestone-walkthrough) · 2026-12-16 UTC

I ran the [drawer walkthrough](../../lab/void/README.md#review-a-drawer-change)
with a fresh 1280 × 960 Dark guest at
`4bfd94b212617e74c5999680330819e3d8924f83` on main
`e8504215c4968007ecd96d76ee16efcfe19f5edd`. The installed programs
matched the build. OpenCode used a local scripted Model. All 56 checks
in `results.json` passed. I inspected the 25 numbered captures in order.

## Where the first message went

- In 01 through 01g I opened a repository and two different Manuscript
  folders, added a second root, opened an alias and created a folder.
  The four empty projects kept their IDs through a Lever restart.
  The fixture contents stayed intact and no harness started.
- In 02 through 09 I typed two lines, hid and reopened the drawer,
  sent the question at home and reopened the answer. It appeared once.
- In 10 every folded heading had a visible **+**. The duplicate names
  read **Folders/Manuscript** and **other/Manuscript**. I clicked
  **+** beside CrowbarOS and typed immediately. In 11 the destination,
  Spare One, High and the unsent message appeared together.
- In 12 and 13 I searched by path with Ctrl+Shift+P. The first Manuscript
  offered only Stub One. Lever named the incompatible Model when I tried
  to send. I moved the second folder aside and tried that destination.
  Lever reported the unavailable folder. Both refusals left the draft
  intact. The count of first messages stayed at one, the home question.
- I restored the folder, returned to CrowbarOS and sent the original
  draft with Spare One and High. In 14 I could see Stop. I left that
  turn working and started three more from the folded heading, one with
  Ctrl+L, Down and Enter and two by clicking **+**. Each ran `pwd` in the
  repository and finished while the original stayed active. In 15 I
  returned to the original thread and released it. In 16 its first turn
  finished in the same folder. The scripted Model received four separate
  first messages, once each. No question entered another thread.
- In 17 **New thread** opened at **No project** with the home Model.
  Closing in 18 returned focus to the terminal. I ran `crowbar-agent`
  from home and from `src/ui` inside the repository. The latter alone
  belonged to CrowbarOS and kept the exact subfolder.

The [shell tests](../../apps/shell/src/drawer/render/tests/projects.rs)
checked the accessible name, the exact primary path, focus below the
first screen, selection by keyboard and the first typed character.

![The same draft after a Model refusal and a missing folder](assets/lever-project-starts-2026-12-16/refusals.png)

## Narrow drawers and separate windows

I used a second fresh build at the same revision with a local driver,
two projects and 20 threads. All 28 checks passed. I inspected all 27
numbered captures. The drawer stayed in one column at 360 and 744 pixels
and used two at 792, 984 and 1,032. I also opened a separate window with
Ctrl+O. I tried each layout in Dark and Light.

In 01 through 24 I opened the list with Ctrl+L. The first folded heading
had a dotted focus ring and a visible **+**. Ctrl+Shift+N started a draft
in Workshop-01. I typed `m` and saw it beside the caret. I cleared it and
pressed Ctrl+N. My **No project** draft still read `hold`. Changing theme
or placement and navigating the list started no extra harness and sent
no Model request.

At 360 pixels I opened two more folders with the same long name.
In 25 the ends were clipped. **early/** and **late/** stayed visible,
as did both start buttons. In 26 the picker wrapped the full paths.
I focused the last row with Up and pressed Enter. In 27 I could see
the exact folder under **late**. Esc returned to the list.

![Folded projects with distinct parent names at 360 pixels](assets/lever-project-starts-2026-12-16/names.png)

I used the default text size and one display. I did not check larger
text, a screen reader or motion.

## Automated checks

The Rust suites passed 3,105 tests with three ignored desktop cases.
One Lever shutdown test also failed on the base with small pipes.
I ran it separately in an isolated user namespace and included its pass
in that total. Both Clippy modes, formatting, guardrails, 158 xtask
tests, 222 lab tests, 90 workflow tests and Python and shell lint passed.

## Input to visible result

I timed all five candidate runs at
`904625adc85a2230981c1eaaf0ebc02b8c3d337f` on main
`785104a5acf7ae20d19e804fa9583006056d45c5`, before the label adjustment for long
duplicate names and the integration of managed project copies.
I repeated the [project timing check](../../lab/void/project-timing.md)
against the [two baseline runs](lever-projects-2026-12-16.md#input-to-visible-result)
at `e8d446ad5766c8a75dd5a6498434b9559e1fafda` on main
`d311a105ea07f040fa60665df503babceaeddbce`. Each run used a fresh
guest. I checked the same fixture and input sequence before measuring
the additional project controls. Navigation started no harness and
sent no Model request.

Each pair is the median and p95 in milliseconds for eight trials.
The p95 is the slowest trial. Spread is the absolute difference
between baseline runs. I checked all eight captures from each new
run in order. One wheel step moved the rows, Ctrl+N focused an empty
home draft and `m` appeared in the composer. At 600 threads the
project headings filled the visible list.

### Two folders and 20 threads

| Input | Baseline | Repeat | Spread | With projects | Repeat |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ctrl+L | 17.75 / 20.23 | 17.47 / 18.10 | 0.28 / 2.13 | 17.74 / 36.75 | 18.93 / 24.10 |
| Wheel step | 16.25 / 19.55 | 15.97 / 18.00 | 0.28 / 1.55 | 16.17 / 20.88 | 18.65 / 19.88 |
| Ctrl+N | 17.71 / 20.53 | 16.64 / 21.17 | 1.07 / 0.64 | 17.82 / 20.85 | 18.95 / 21.43 |
| First letter | 18.25 / 20.46 | 17.30 / 21.02 | 0.95 / 0.56 | 15.94 / 23.55 | 19.36 / 24.04 |
| Sampling interval | 5.80 / 7.63 | 5.59 / 7.48 | 0.21 / 0.15 | 5.61 / 8.02 | 6.30 / 7.99 |

### 30 folders and 600 threads

| Input | Baseline | Repeat | Spread | With projects | Repeat | Builds paused |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ctrl+L | 83.72 / 92.01 | 81.90 / 92.64 | 1.82 / 0.63 | 88.62 / 98.14 | 87.13 / 94.17 | 81.84 / 111.59 |
| Wheel step | 52.70 / 80.34 | 56.88 / 61.46 | 4.18 / 18.88 | 60.40 / 73.86 | 60.95 / 72.32 | 54.35 / 58.76 |
| Ctrl+N | 26.05 / 30.56 | 23.45 / 36.72 | 2.60 / 6.16 | 29.00 / 33.55 | 30.45 / 31.35 | 28.64 / 102.25 |
| First letter | 20.59 / 32.35 | 21.70 / 24.62 | 1.11 / 7.73 | 20.67 / 25.19 | 21.41 / 25.55 | 20.93 / 24.95 |
| Sampling interval | 5.41 / 7.36 | 5.40 / 7.27 | 0.01 / 0.09 | 5.66 / 7.32 | 5.57 / 7.64 | 5.28 / 7.37 |

### Starting from the folded heading

After those inputs I used the same QMP display sampling with a local
extension. From Ctrl+L on Workshop-01, Right exposed its primary path,
Left folded it again and Down selected **+**. Enter focused a new
Workshop-01 draft. I typed `m`, cleared it and returned to **No project**.
I checked the folder, controls, draft text and matching frame after each
input. The first pass established reference frames and was untimed.

| Input | Small | Small repeat | Large | Large repeat | Large with builds paused |
| --- | ---: | ---: | ---: | ---: | ---: |
| Right | 16.50 / 17.94 | 18.26 / 21.06 | 62.01 / 89.40 | 67.24 / 72.93 | 62.59 / 68.52 |
| Left | 16.07 / 20.07 | 17.68 / 19.96 | 66.56 / 84.03 | 72.77 / 132.00 | 61.26 / 73.41 |
| Enter on **+** | 15.80 / 17.41 | 18.02 / 19.82 | 28.65 / 31.14 | 30.83 / 38.84 | 28.85 / 31.52 |
| First letter | 16.77 / 20.34 | 17.27 / 18.50 | 25.53 / 28.57 | 22.79 / 27.46 | 19.68 / 24.26 |
| Sampling interval | 5.33 / 7.19 | 5.92 / 7.53 | 5.72 / 7.40 | 5.89 / 7.87 | 5.45 / 6.80 |

The first small run reached 36.75 ms at p95 for list opening. On repeat it
reached 24.10 ms. The first two large runs overlapped other local work.
The median wheel step took 7.70 and 8.25 ms longer than the first
baseline. With local builds paused it took 1.65 ms longer, within the
4.18 ms baseline spread. That last run included a 111.59 ms list opening
and a 102.25 ms home draft. The large fold reached 132.00 ms on the
second run. Eight samples and display sampling leave the cause of
those slower frames open.

I did not time continuous scrolling, background activity, Stop, search
or live inference. The tests used the default text size on one display.
