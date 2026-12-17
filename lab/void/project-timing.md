# Time the Agent drawer

Use the [desktop lab](README.md#check-a-desktop-change) on one quiet host.
Run one check at a time from the repository root. Each command that measures
input builds a fresh lab image and boots a disposable copy. Keep the same
timing driver on both revisions. For a baseline that predates this driver,
apply just the lab commit to a clean branch at that revision.

Run twice on the baseline without durable projects. The two folded headings
fit without scrolling, so use `--no-scroll` on all small runs. Repeat with
`size=large` and omit `--no-scroll` on all three runs to measure scrolling.

```sh
size=small
lab/void/project_timing.py --baseline --size "$size" --no-scroll --output ".lab/$size-before.json"
lab/void/project_timing.py --baseline --size "$size" --no-scroll --output ".lab/$size-repeat.json"
```

On the candidate run both sizes again, comparing each with its own baseline.

```sh
size=small
lab/void/project_timing.py --size "$size" --no-scroll --output ".lab/$size-after.json"
lab/void/project_timing.py compare ".lab/$size-before.json" ".lab/$size-after.json" --repeat ".lab/$size-repeat.json"
```

The small fixture has 2 folders and 20 threads, the large one 30 folders and
600 threads. Both builds get the same synthetic folders, working directories,
titles, timestamps and one completed turn per thread. The [scenario](scenarios/project_timing.py)
stops Lever to fill the empty guest store, then restarts it. The candidate
opens each folder through Lever and waits for it to recognize the saved
threads. The check verifies every thread's folder and membership, then
waits for the same projects in the drawer. It tracks folded headings
on the candidate and thread rows on the baseline. Only the local
scripted Model is configured. A catalog refresh can start OpenCode during
setup. Navigation must cause no further harness start and the stub must
receive no Model requests.

One untimed pass establishes the expected pixels on the 1280 × 960 Dark
desktop. Each of eight trials times QMP input to the first matching display
sample on one host clock. The check then reads the shell's controls and
draft outside the timed interval. Inspect the first trial's captures in order.

| Input | Capture | Expected result |
| --- | --- | --- |
| Ctrl+L from an empty draft | `project-01-list.png` | The list starts with saved project headings when there are any. With 30 projects they fill the visible area. |
| One wheel step down | `project-02-scroll.png` | The same visible rows move up. |
| Ctrl+N | `project-03-draft.png` | The empty message box has the keyboard and the destination is **No project**. |
| Type `m` | `project-04-type.png` | The first letter appears without a click. Backspace resets the trial. |

Keep `--runs` (1–30) the same across builds. With eight trials the nearest-rank
p95 is the slowest sample. If a wheel step cannot be verified, use
`--no-scroll` on all builds and report scrolling as unmeasured. This skips
the second capture and numbers the remaining ones in order.
Offline comparison recomputes medians and p95 from
`project-timing.json`. Add `--json` for structured results. Positive deltas mean
slower. Treat shifts within the absolute baseline difference or sampling p95
as inconclusive. QEMU sampling adds overhead and misses intermediate frames.
This measures warm, idle navigation. It does not cover sustained scrolling,
background activity, search, folded work or Stop.

Report revisions, base on main, counts, timing spread, visible results and
any states missed. Keep raw captures and logs local. Use `--no-build` only
to try the driver. Comparison rejects reused images.

## Type and scroll in a long thread

Use `--size long` for one project with one thread. Each of its 160 completed
turns has eight finished acts and a Markdown answer. The check unfolds the
project, opens the thread, loads earlier turns until all 160 are present and
returns to the bottom before taking samples. Keep projects enabled on both
builds.

Run the first two commands on the baseline, then the last two on the candidate.

```sh
lab/void/project_timing.py --size long --output .lab/before.json
lab/void/project_timing.py --size long --output .lab/repeat.json
lab/void/project_timing.py --size long --output .lab/after.json
lab/void/project_timing.py compare .lab/before.json .lab/after.json --repeat .lab/repeat.json
```

In `project-01-type.png`, look for `m` in the message box below Route 160.
Backspace clears it. In `project-02-scroll.png`, the same turns should
have moved down after one wheel step up. A wheel step down restores the
starting view for the next trial. The timing excludes opening and paging.
