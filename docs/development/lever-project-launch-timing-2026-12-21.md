# Launching independent threads by project name

On 2026-12-21 I checked `3a1118b5f` over `8a73adf43` on main. The
terminal runs used local debug builds of Lever and `crowbar-agent` and
a scripted OpenCode harness in an empty home. No live Model ran.

## Time to a terminal link

I used the [project fixtures](../../lab/void/scenarios/project_timing.py)
to seed completed threads, registered the folders with Lever and checked
each thread's project. I started a fresh service and store for each row.
I ran `crowbar-agent projects` and checked each name, folder and ID.

For each launch I picked a Workshop folder by name, supplied a distinct
title and key, and left the message empty. I repeated the command with
the same key. I timed the client from process start through exit after
printing the link. Each row excludes one warm-up pair and includes 20
launches and 20 replays. The p95 is the 19th of 20 ordered samples.

| Projects | Initial threads | Run | Launch median | Launch p95 | Replay median | Replay p95 |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 2 | 20 | 1 | 5.06 ms | 6.77 ms | 3.68 ms | 4.86 ms |
| 2 | 20 | 2 | 6.60 ms | 8.57 ms | 4.72 ms | 5.58 ms |
| 30 | 600 | 1 | 9.65 ms | 11.70 ms | 4.66 ms | 5.47 ms |
| 30 | 600 | 2 | 9.91 ms | 12.47 ms | 4.56 ms | 7.01 ms |

Each run added exactly 21 threads including the warm-up. Every link
pointed to its expected folder. Every replay returned the same link.
Changing the title under the last key failed. After a Lever restart,
replaying the original command still returned the same link. The
scripted harness received no prompts. These timings cover local
terminal launches without a first turn.

## Drawer and terminal

A fresh `lab/void/desktop_check.py --only project-launch` run passed all
14 checks. I inspected the six numbered captures in order. Both Books
folders stayed visible until I chose one. The link opened the second
folder and Back restored the source draft and caret. Typing Garden
highlighted the unique match. Enter started independent work and left
the source in front. The terminal kept focus when I launched with the
drawer closed. The [desktop walkthrough](lever-project-launch-2026-12-21.md)
describes the same inputs and the separate layout checks.

The drawer's retry applies while the shell stays open. Restarting the
shell loses an unconfirmed launch's text and key.
