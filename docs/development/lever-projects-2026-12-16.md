# Opening a project before the first message

[Delivery 1a](https://github.com/crowbaros/crowbaros/issues/1319) · [First milestone](lever-project-issues.md#first-milestone-walkthrough) · 2026-12-16 UTC

## What Lever kept

The person and drawer socket tests opened an ordinary folder and a
repository with no Model configured. Opening the repository through a
symbolic link returned the original ID. Adding another folder twice kept
one entry. Creating a different folder of the same name gave it its own ID.
Both projects survived a restart without any threads. The original files
and their contents were unchanged. Opening a missing folder, creating over
an existing name and replacing a saved folder all produced errors.

A scripted terminal session appeared in the drawer's list with the project
of its enclosing folder and its own working directory. The RPC log showed
no history load or prompt. Nested and shared folders offered both projects.
A replacement could not silently settle that choice. Choosing a project,
archiving the thread and restarting preserved the choice and the archive.
Another thread kept **No project**. Making the current folder a project kept
the same harness session for both messages.

The store tests opened a version 26 record twice. The pending project
handoff identified one existing folder. Its thread and a thread in a
subfolder shared one project ID. A missing folder stayed missing, an
unrelated folder stayed outside the catalog and the second open had no
pending matches. Thread IDs, turns, timestamps, files and archive state
survived both opens. A second fixture placed 600 incoming sessions in
30 projects, in batches of at most 64 distinct working directories.

## On the desktop

I ran the [drawer check](../../lab/void/README.md#review-a-drawer-change)
on a fresh 1280 × 960 guest built from
`94e613bdfcb11cdc5441390547df0e6a7cca4b92` on main
`d311a105ea07f040fa60665df503babceaeddbce`. The build matched the
installed programs. All 38 checks passed in `results.json`. I inspected
the 16 numbered frames in order. The data and the Model were scripted.

- In 01 and 01a, Super+Space offered **Add project** alongside setup.
  Ctrl+P opened the picker with keyboard focus on **Open folder**.
- In [01b](assets/lever-projects-2026-12-16/repository.png), I entered a
  subfolder of the CrowbarOS fixture. I could read the current path,
  the repository root on a separate row and the folder name beside
  **Open this folder**. Enter went to the root. Ctrl+Enter opened it.
- In 01c and 01d, I opened the ordinary Manuscript folder and added
  Drawings. Opening the symbolic link returned both paths. In 01e the
  full destination appeared while I typed. The directory did not exist
  until I confirmed creation. The check compared file hashes, mode bits,
  modification times and the symbolic link target before and after.
- [01f](assets/lever-projects-2026-12-16/projects.png) showed both
  Manuscript projects. The longer path wrapped onto a second line.
  The four projects kept their IDs across a Lever restart. In 01g the
  original Manuscript still showed both folders. Lever reported no
  harness start, and the stub had received no prompt.
- In 02–05, the composer had focus after Model setup. I typed two lines,
  put the drawer away and summoned it with both lines intact. Enter sent
  one question at home. In 06–09 I opened the list and returned to the
  same reply. The row read **No project**. The nested list, code block,
  quote and last line remained legible. Closing returned focus to the
  terminal. The stub received no second message.

The shell tests also exercised Ctrl+Shift+P, the accessible names of the
offered projects and **No project**, Stop during folder selection, a
delayed reply after closing and reopening the picker, and the last row
of a long list at 360 × 480.

## Input to visible result

I used the [timing driver](../../lab/void/project-timing.md) on the same
synthetic threads in the same order. Both clean baseline builds were main
plus the driver at `e8d446ad5766c8a75dd5a6498434b9559e1fafda`. The
candidate opened the same folders as projects. Lever placed every thread.
After the setup probe, navigation started no harness and sent no Model request.

Each pair is the median and p95 in milliseconds. For each input there was
one warm-up and eight measured trials. The nearest-rank p95 is the slowest
of the eight. Change is the candidate minus the first baseline. Variation
is the absolute difference between the two baselines. I checked the list,
the same rows moving upward, the empty composer and the first `m` in
the captures and shell state. The display sampling intervals give a lower
bound on the precision of these comparisons.

### Two folders and 20 threads

| Input | Baseline | Repeat | Projects | Change | Variation |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ctrl+L | 17.75 / 20.23 | 17.47 / 18.10 | 18.61 / 19.95 | +0.86 / -0.28 | 0.28 / 2.13 |
| One wheel step | 16.25 / 19.55 | 15.97 / 18.00 | 17.07 / 18.90 | +0.82 / -0.65 | 0.28 / 1.55 |
| Ctrl+N | 17.71 / 20.53 | 16.64 / 21.17 | 18.97 / 19.77 | +1.26 / -0.76 | 1.07 / 0.64 |
| First letter | 18.25 / 20.46 | 17.30 / 21.02 | 19.80 / 22.07 | +1.55 / +1.61 | 0.95 / 0.56 |
| Display sampling interval | 5.80 / 7.63 | 5.59 / 7.48 | 6.27 / 7.99 | +0.47 / +0.36 | 0.21 / 0.15 |

### 30 folders and 600 threads

| Input | Baseline | Repeat | Projects | Change | Variation |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ctrl+L | 83.72 / 92.01 | 81.90 / 92.64 | 91.83 / 175.31 | +8.11 / +83.30 | 1.82 / 0.63 |
| One wheel step | 52.70 / 80.34 | 56.88 / 61.46 | 61.76 / 71.33 | +9.06 / -9.01 | 4.18 / 18.88 |
| Ctrl+N | 26.05 / 30.56 | 23.45 / 36.72 | 29.81 / 33.99 | +3.76 / +3.43 | 2.60 / 6.16 |
| First letter | 20.59 / 32.35 | 21.70 / 24.62 | 24.65 / 34.12 | +4.06 / +1.77 | 1.11 / 7.73 |
| Display sampling interval | 5.41 / 7.36 | 5.40 / 7.27 | 6.10 / 9.97 | +0.69 / +2.61 | 0.01 / 0.09 |

### Opening and inspecting projects

After the comparable inputs, I used the same sampling method for four
more actions. The warm-up established the expected frame for each.
I checked the project IDs and controls after the timed input. Two Down
presses selected Workshop-01 before timing Enter. Each Escape went
back one level. These are first measurements on the candidate.

| Input | Two projects | 30 projects |
| --- | ---: | ---: |
| Ctrl+P | 18.86 / 23.05 | 21.51 / 25.07 |
| Enter on Workshop-01 | 18.42 / 19.27 | 18.45 / 19.27 |
| Escape to projects | 19.11 / 19.69 | 18.64 / 23.58 |
| Escape to the composer | 18.42 / 20.96 | 18.36 / 20.34 |
| Display sampling interval | 6.05 / 7.92 | 5.86 / 7.44 |

## Checking the slowest trial

The largest median shift with 20 threads was 1.55 ms. The sampling
interval reached 7.99 ms at p95. With 600 threads two list openings
took 175.31 and 155.40 ms during a run that overlapped local tests.
I repeated the 600-thread check after the tests finished, on
`5568910e1c68b2fde68aba10ed6882ee624357c9`. All three checks passed.
No additional harness or Model ran. The four frames showed the same
list, wheel movement, empty draft and first letter.

| Input | Repeat with projects | Change from first baseline |
| --- | ---: | ---: |
| Ctrl+L | 77.69 / 105.39 | −6.03 / +13.38 |
| One wheel step | 52.92 / 70.67 | +0.22 / −9.67 |
| Ctrl+N | 24.93 / 31.91 | −1.12 / +1.35 |
| First letter | 18.14 / 21.58 | −2.45 / −10.77 |
| Display sampling interval | 5.25 / 7.68 | −0.16 / +0.32 |

The list median moved in opposite directions across the two runs.
Its slowest sample exceeded both baselines in each run. Eight samples
per run leave the cause of that variation open.

## Width, focus and theme

I repeated the small fixture in a fresh guest at
`5568910e1c68b2fde68aba10ed6882ee624357c9` on the same base. The
only difference from the first guest was a shorter architecture check
table. I typed `hold` in a new draft, pressed Ctrl+L and changed width
with Ctrl+Alt+Left and Ctrl+Alt+Right. At 360 and 744 pixels I saw
one list. At 792, 984 and 1,032 I saw the list beside the thread area.
Ctrl+O put the drawer in a separate window. I switched from Dark to
Light and repeated the widths in reverse order.

The 12 list frames on each build kept the draft and the saved rows.
On the candidate, Ctrl+P offered both folders in every layout. Escape
returned to the list. In [the 360-pixel picker](assets/lever-projects-2026-12-16/long-names.png)
two identical long names ended in ellipses. Their paths wrapped in
full. Up focused the last row and Enter showed its full primary path.
The outline was visible against both themes. All 28 checks passed.

These runs used the default text size. I did not test larger text,
multiple displays or a live Model. Starting independent threads from
a project heading, restoring several drafts and navigating requests
in folded groups belong to the remaining first milestone checks.
