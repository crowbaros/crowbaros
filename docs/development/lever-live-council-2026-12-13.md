# A live council through three providers

On December 13, 2026 UTC, a signed-in Codex parent ran the
[council skill](../../base/desktop/skills/council/SKILL.md) twice with
Lever at `5630131d2`. The first group returned three reviews. The second
returned two reviews and a stopped assignment. Each group led to one
cited synthesis in the parent. This covers
[L06](lever-issues.md#l06-demonstrate-a-live-council-with-three-providers).

## Fixture and choices

Each run used Bubblewrap, a temporary home and Lever store, the same
shipped skill and a writable synthetic Git repository. The parent ran
GPT 6.3 Astra at high effort through Codex CLI 0.177.1 with Full access.
Every Model reply came from a signed-in harness. Local scripts drove
the sockets and recorded timing, tool names and settings while passing
the harness messages through unchanged.

The base was `ae5a0f91c8fcb8835aee17ad3a75b4460f6d0e65` and the head
was `cc06727e7e23a142cba286f886bbd58cd2f1b264` in that sample repository.
Line 2 of `limits.py` changed `size < 3` to `size <= 3`. The notes said
to keep the existing limit for pending batches and left the proposed
capacity of three unconfirmed for this release. Each brief named both
commits and asked the reviewer to read the supplied Git diff, source
and notes, check sizes 2, 3 and 4, score the change and identify missing
evidence. Neither run changed the fixture files or Git revision.

The person socket loaded the three catalogs and effort choices and sent
the council request. The parent read the skill, called `review_targets`
and called `delegate` once with the three exact choices in order.
All three reported `available`. Each child had its own thread and session,
one assigned turn and `read-only+never` access.

| Reviewer | Evidence for the live assignment | Effort |
| --- | --- | --- |
| Claude Opus | Claude Code 2.1.345 resolved `opus` to `claude-opus-5-5`. The live settings confirmed the resolved Model and effort. | high |
| Gemini Neon | Official Antigravity CLI 1.5.30 selected `gemini-4-neon`. The [session check](lever-antigravity-session-2026-12-13.md) required `gemini-4-neon-high` before the brief. | high |
| GPT 6.3 Astra | Codex CLI 0.177.1 confirmed `gpt-6.3-astra` and the read-only sandbox. The assigned turn requested the same Model and effort. | high |

## Overlap and inspection

The check matched each child’s saved harness session ID to its actual
prompt. At that point all three distinct sessions had received a brief
and all three tasks were still working. The table gives approximate
seconds since the parent request, from each brief to its harness result.
It excludes preflight messages and other processes such as title runs.

| Trial | Claude Opus | Gemini Neon | GPT 6.3 Astra |
| --- | --- | --- | --- |
| Complete | 17.16 to 31.17 | 17.69 to 39.85 | 17.20 to 28.60 |
| Stop the middle reviewer | 19.65 to 34.30 | 20.19 to 22.34 | 19.70 to 32.55 |

While all three worked, the client opened a fresh drawer connection to
the surface socket for each child, closed it and repeated the sequence.
Each `resume` and `review-parent` pair showed the assigned child and
turn, both revisions in the brief, the correct parent and the same
three tasks in order. A preliminary attempt used the person socket
for the drawer-only parent lookup and ended early. The table covers
the two complete trials using the surface socket. No window was drawn.
The [graphical walkthrough](lever-issues.md#l11-check-the-review-drawer-on-a-running-desktop)
is separate.

## What returned

- **Complete.** All three found that only size 3 changed and recommended
  holding the merge. The parent cited turn 1 of each child and distinguished
  their risk assessments. Opus scored the fixture 4/10, Neon 3/10 and
  Astra 5/10. The synthesis identified missing owner confirmation,
  caller context for pending batches and regression coverage.
- **Stop.** The person socket sent `stop` for the second child's first
  turn after the brief. It returned `ok` and Antigravity reported
  cancellation. Reopening that child showed `stopped` and no answer.
  The other two finished. The parent cited all three assigned turns,
  gave the stopped reviewer no score or verdict, and reported the two
  remaining scores of 4/10 and 5/10, agreement on the risk and the
  unresolved release decision.

In each trial the original turn ended after submission. The parent
received one automatic `task-result` turn and checked the findings
against the fixture. The saved group reported `delivered` once.
The [scripted trials](lever-council-2026-12-13.md) cover controlled
completion order and a parent calling `cancel_task` separately.
