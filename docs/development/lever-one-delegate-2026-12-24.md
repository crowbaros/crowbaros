# One kind of delegate on real programs

On December 24, 2026 UTC I ran a real Antigravity parent through Lever in a
CrowbarOS guest and gave its delegates work in a small C project with one
failing test. I also ran the delegate tests on the real Codex, OpenCode and
Claude Code programs, offline with scripted Models and throwaway accounts.

## A live Antigravity parent

The parent was Antigravity 1.6.4 on Gemini Helium in Full access. It read the
shipped delegation guide, called `delegate_targets` and gave three assignments
in one request without naming an access: two to Codex 0.177.3 and one to
Antigravity.

| | Antigravity delegate | Codex delegates |
| --- | --- | --- |
| Offered | Full access, the parent's own | First refused, because no thread had used the folder and its Models were unread. After they were read, Full access |
| Card before the start | None | None |
| Git | Printed both commits | Did not run |
| Network | `curl` got `HTTP/2 200` from `example.org` | Did not run |
| Build and test | Built the program and ran its test, which wrote to `build/` and failed as planned | Did not run |
| Changed files | `README.md`, reported as its own | None |

Two assignments named `README.md`. The receipt and both rows warned that the
other task may change it too, before either had started. The parent then took
one report for the group, checked the folder with Git and named the tasks that
had not run.

Codex did not answer in this run, so its delegates never did their work.
Trying them still found faults that every offline test had missed:

- The first Codex thread with write access in a Git repository makes Codex
  mark the repository as trusted. That raises Codex's own default access, and
  Lever took it for a changed permission and stopped. A chosen access now
  stands while Codex's default allows at least as much as before.
- A refusal over unread Models said nothing about what to do. It now names
  `list_harnesses`.
- The parent heard only that a task “failed during setup”. It now gets the
  reason when the words are Lever's own.

## Offline

| Program | Versions | Delegate and access tests |
| --- | --- | --- |
| Codex | 0.177.3, 0.180.0 | 23 passed on each, with a repository Codex did not trust yet, two delegates at once and two instances with different settings |
| OpenCode | 2.4.5, 2.6.7 | 4 passed on each |
| Claude Code | 2.1.354 | 7 passed, and 4 of its command sandbox |

## What this leaves out

No council of three harnesses has run live. Codex and Antigravity still have to
review one change from the same parent. Claude Code was not signed in, so it
ran offline only. I did not open the drawer in the guest.
