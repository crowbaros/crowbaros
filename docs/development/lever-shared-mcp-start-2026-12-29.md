# Starting shared MCP servers on the first call

On December 29, 2026 UTC, four harnesses each ran a thread with four
shared commands. A first answer that used no tools left four server
processes running with launch at session start and zero with launch on
demand. Four Lever adapters stayed running in both cases. Calling one
tool then started just its server on demand. All 24 threads returned
the expected answer and called the chosen tool exactly once.

## Results

Each pair gives the median with launch at session start followed by the
median on demand. The first answer used no tools. The next answer
included the first tool call. Times cover whole turns in milliseconds.

| Harness | First answer (ms) | Answer with tool (ms) | Idle adapters and servers (KiB) | After one call (KiB) |
| --- | --- | --- | --- | --- |
| Antigravity CLI 1.6.5 | 293 → 297 | 59 → 68 | 56,440 → 20,760 | 56,440 → 36,625 |
| Claude Code 2.1.358 | 153 → 136 | 66 → 82 | 57,180 → 20,781 | 57,180 → 36,620 |
| Codex 0.180.0 | 129 → 131 | 60 → 89 | 56,296 → 20,762 | 56,296 → 35,999 |
| OpenCode 2.6.7 | 547 → 534 | 101 → 119 | 57,456 → 20,672 | 57,456 → 36,528 |

Idle memory for these processes fell by about 35 MiB per thread.
The first answer took less time in two clients and more in two. The
turn that used a tool took longer in all four. Three runs per case
with small local commands and scripted answers give no general speed
estimate for live Models or other servers.

## Method

The two builds used the common setup from the
[four-client checks](lever-shared-mcp-calls-2026-12-29.md) and the same
measurement fixture. Lever at `73be577f02` started every server with the
session. At `a062493c64` the default was on demand. The measurement
fixture added process counters, scripted a turn without tools and
sampled the test process tree. Each client ran three times per build,
one at a time, with fresh temporary state and local Model endpoints.
No personal accounts or live inference were used.

Each run saved and checked four enabled copies of the same Python
command named books, atlas, travel and notes. Each offered one tool.
Setup ran each command once for Check in both builds, plus once for
Save in the on-demand build. Timing began after setup. The thread sent
“Read the index.” and received “ready”. After 550 ms the check counted
launches and summed proportional set size from `smaps_rollup` for the
thread's four `mcp-server` adapters and their Python servers. It excluded
the main Lever process, the harness and the scripted Model. The next
message, “Make the calls”, selected `shared_book` from books and
returned “The illustrated fixture”. The check sampled memory again
and verified that only books recorded a call. Both timers ran from
sending the message until the turn's completion event.
