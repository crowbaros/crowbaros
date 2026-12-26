# Delegates in their own copies

On December 26, 2026 UTC I gave work to delegates that each had [their own copy
of the project](../../lever/README.md#where-a-delegate-works): in the drawer of
a CrowbarOS guest, on the real Codex, Claude Code and OpenCode programs, and
with four copies at once to count what Lever needs for them. Nothing used an
account or a hosted Model.

## In the drawer

The [route](../../lab/void/README.md#review-delegates-in-copies) booted fresh
builds of `0921dcb28` and `922b0a75e` in a disposable guest. All 22 checks passed
on both. Between the two only tests changed: the route now compares every file
and folder of both copies outside `.git`, and accepts no other tooltip than the
copy's. With that tooltip taken out of the drawer it fails.

These runs showed two notes that read like warnings with nothing wrong. Both were
corrected, and a fresh build of `d19c7703c` passed all 23 checks. The pictures of
the rows, of the preparation and of the stopped turn are from that run, the other
three from the first.

Lever, the drawer and the terminal client were real, and keys and clicks came
through QEMU. The parent and its delegates were scripted Codex sessions with Full
access that ran real shell commands. Lever was set to ask before the Agent gives
work.

The project was a small Git repository with an uncommitted edit and an untracked
file. Its check looks for one word in a chapter, and fails until that is
repaired.

| Step | What I saw |
| --- | --- |
| The parent gave a repair and a plan and chose no place | The [card](assets/lever-delegate-copies-2026-12-26/card.jpg) named the project folder for both and offered **Allow once**, **Allow in separate copies** and **Decline** |
| Alt+2 | Both started in copies. The [rows](assets/lever-delegate-copies-2026-12-26/rows.jpg) said **Own copy**. The finished one said “Changed chapter.txt.” and that its changes are not in the project |
| The repair ran the check | It passed in the first copy. Outside `.git` nothing else differed there, and the second copy still had exactly the project's files, with the uncommitted edit. Every file of the project was the same, `.git` included |
| `crowbar-agent tasks` | Named both copies with their paths |
| I opened the first delegate and pointed at **Own copy** in its header | The [tooltip](assets/lever-delegate-copies-2026-12-26/header.jpg) named the project, the copy's folder and branch, and said “Made from: Current work” and “Everything was copied.” |
| The parent asked for the same check in the project folder, and for a copy to compare with a commit that isn't there | The check failed there, so the repair had not reached the project. The other task was [refused](assets/lever-delegate-copies-2026-12-26/refused.jpg) with the reason. It got no brief and left no folder |
| I typed a draft. The parent asked for a copy of the project with 120,000 more files, and I pressed Alt+1 | The turn [said](assets/lever-delegate-copies-2026-12-26/preparing.jpg) in muted text above **Working** that a copy was being prepared, with **Stop** below the draft |
| **Stop** while the copy was being made | The turn [stopped](assets/lever-delegate-copies-2026-12-26/stopped.jpg) with no task, and no longer said that a copy was being prepared. The half-made copy was gone, no brief was sent, the project was unchanged and the draft was still there. The parent was told “The work was stopped before it began. No task was given and the project was left as it is.” |

The two corrected notes were these.

- The note about preparing a copy had the look of a warning and stayed in the turn
  afterwards. It is now a muted line that goes once the copies are made or the work
  is stopped.
- A file that a delegate's command changed in its own copy was told as “Lever
  can’t tell who changed it”, in the color of a warning. While no other thread is
  in that copy, the row now tells it as the delegate's change. The parent's report
  still lists it as `unattributed`, since the person could have edited it.

Two more things stood out and are as they were.

- When a request has only one task and its copy can't be made, there is no row.
  The reason goes to the Agent, which has to pass it on. I saw that in a trial
  before this run.
- After Alt+2 the drawer stayed where the card had been, and the new rows were
  below the edge until I chose **Jump to latest**.

## On the real programs

One [request](../../lever/tests/suite/codex/real_copies.rs) gave the same brief
to Codex, Claude Code and OpenCode, each in its own copy with `compare_with`.
Lever, its bridge and the three harness programs were real, offline, each with a
scripted Model and a throwaway home. The parent was a scripted Codex. The project
had one edited and one untracked file.

Each delegate ran a command that overwrote one file, added one and deleted one.
It then waited until all three had written before it read its own files again.

| | Codex 0.177.0, OpenCode 2.4.5 | Codex 0.180.0, OpenCode 2.6.7 |
| --- | --- | --- |
| Claude Code | 2.1.354 | 2.1.354 |
| All three at work at once | Yes | Yes |
| The project afterwards | The same bytes, `.git` included | The same |
| Each copy afterwards | The files it was given, with only its own three changes | The same |
| The [command that shows a delegate's changes](../../lever/README.md#where-a-delegate-works) | Named exactly those three | The same |
| `git diff lever-base lever-start` | Named exactly the edited and the untracked file of the project | The same |

It passed at least four times on each set of versions. With all three in the project
folder the same test fails.

The other real-program tests ran on `922b0a75e`. Those that concern copies hold
that each harness follows the project's own rules there, also from a settings
file that Git ignores. Codex does so in a project that it trusts, and follows no
settings of one that it doesn't.

| Program | Versions | Passed on each |
| --- | --- | --- |
| Codex | 0.177.0, 0.180.0 | 36 of 36 tests |
| OpenCode | 2.4.5, 2.6.7 | 8 of 8 |
| Claude Code | 2.1.354 | 10 of 10 |

## Open files and memory

Lever makes at most four copies at once, three of them for delegates. I had it
make all four: a parent that itself worked in a copy gave three tasks in copies
of that copy, and the person asked for a copy of the project at the same moment.
Each had `compare_with`. This was a release build. I read its open files every
one or two milliseconds and its memory every ten.

The project was this repository, with 5,589 files and 307 MiB. The second one was
made to be hard: 60 folders inside each other. Lever copies at most 64.

The table has the most that was in use at once. For four copies it covers the
first two or three rounds after Lever started with this repository, and up to
five with the deep one. Later rounds needed more, as the list below it says.

| | Before | One copy | Four copies |
| --- | --- | --- | --- |
| Open files, this repository | 46 to 51 | 90 | 133 to 155 |
| Open files, 60 folders deep | 46 to 50 | 187 to 225 | 411 to 562 |
| Lever's own memory, this repository | 31 to 37 MiB | 75 MiB | 144 to 231 MiB |
| With the project's Git files that it maps | 57 to 67 MiB | 371 to 378 MiB | 391 to 485 MiB |

The three delegates' copies took 17 to 22 seconds and the person's 10 to 14. The
computer was busy with other work, so read these as upper bounds.

- **Open files.** In the guest, Lever may have 1,024 files open. Each folder on
  the way down takes about three. By that arithmetic four copies 64 folders deep
  need about 820 at once. I did not run into the limit. Many sessions at work
  beside such copies could.
- **Memory.** Lever keeps some of it after the copies are done. In nine rounds of
  four copies of this repository its own memory at rest grew from 74 to about
  240 MiB and stayed there from the sixth round on. With `MALLOC_ARENA_MAX=1` it
  stayed at 130 MiB from the first round on. So nothing leaks: the C library keeps
  what each worker has freed.
- **Later rounds.** While copies were made, Lever's own memory rose from 144 MiB in
  the first of the nine rounds to 358 MiB in the seventh, and was 338 and 335 MiB
  in the last two. The highest total was 601 MiB. With `MALLOC_ARENA_MAX=1` the
  most was 140 MiB of its own and 436 MiB in total. Up to 203 files were open,
  since the sessions of finished delegates stay for a while.

## What this leaves out

- No hosted Model chose a copy, followed the guide or brought work back. No
  council ran in copies.
- In the guest every harness was scripted. The real programs ran without the
  drawer, and Antigravity did not run.
- The guest route covers Dark at one width and the usual text size. It doesn't
  answer with **Allow in the project folder**, hover a row, stop with
  Super+Escape or restart Lever during a copy. Lever's own tests cover the
  answer and the restart.
- I did not try a plain folder without Git in the guest, or any of this on real
  hardware.
- The test of all three programs needs them installed together, so no workflow
  runs it.
