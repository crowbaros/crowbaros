# Delivering delegation in Lever

**First milestone.** All 16 pieces below have merged. The
[Lever plan](lever-plan.md#merged-work) links their issues and pull
requests. See the [remaining deliveries](lever-issues.md) for the live
council, graphical checks and work beyond the first milestone.

Start with one local assignment. Finish the first milestone
when a person can say “Run the council”, inspect three independent reviews
and get one answer. Keep normal threads and harness subagents usable after
every merge. No team setup is necessary.

[Vision](../VISION.md#when-threads-work-together) ·
[Design rules](../architecture.md#delegation-between-threads) ·
[Source review, alternatives and failure cases](../research/lever-delegation.md)

## What counts as the first council

A skill gives three explicitly chosen reviewers the same change to review.
The drawer shows **Reviewing the change · 3 working** at the turn that
asked. Open a row to see the child's record, answer a request, steer
it or stop it. Close it and the parent is where the person left it. The
work continues with the drawer closed. A terminal sees the same work.

The parent can finish its turn. Lever delivers the saved answers together
without a polling loop. The next answer identifies agreement, disagreement,
missing reviews and the evidence for each finding. The person can follow
each reference. A failed reviewer is visible even when the other two
agree. The shell needs no special knowledge of councils.

For this milestone a group is a fixed, ordered list. A task gets a fresh
child on this machine, one assignment at a time, with no further Lever
delegation from that child. Keep the existing harness's native subagents.
Start with independent reviews and explicit permission checks. Keep shared
editing, isolated copies, persistent members, arbitrary dependency graphs,
remote execution and live desktop previews off this path.

The [council skill](../../base/desktop/skills/council/SKILL.md) uses
the [four Crowbar tools](../../lever/README.md#reviews-through-the-crowbar-bridge).
The [council check](lever-council-2026-12-13.md) covers OpenCode and
Codex parents with three Codex reviewers and records the remaining
limits on a live demonstration.

## First pieces

Each row describes a delivery and its proof. The letters and numbers
identify the same work in the Lever plan. Follow the prerequisites in
the second column. Land a refactor through an existing caller. If a
split would leave an unused interface, keep its first caller with it.
Only expose a way to start a child once the person can find and stop it.

### A. Prepare the turn and check the harness

| Piece | Needs | Outcome and proof |
| --- | --- | --- |
| A1. Identify who starts a turn | Existing send path | In [ops](../../lever/src/service/ops.rs) and [record](../../lever/src/service/record.rs), separate caller authority, message origin and input from the drawer. Characterize ordinary sends, queued messages, harness turns and waits. Assert the same saved history, last pick, Stop holds and desktop context through the existing sockets. |
| A2. Separate recording from launch | A1 | Split turn preparation, the SQLite write and starting a recorded turn. Ordinary sends still use all three. A failed write launches nothing. A failed launch leaves one failed turn. Test attachments, held prompts, mode changes and harness moves. |
| A3. Establish which harnesses can take reviews | Existing adapters | Exercise one adapter at a time. Check main-session identity for parents and actual Model, effort, folder, access and cancellation for children. Record evidence by capability, including unknowns. Prove an unsupported choice sends no brief. Reuse access checks on existing moves where applicable. |
| A4. Keep a machine turn's origin with its first write | A2 | Record an existing wait's origin during turn creation and reuse the same eligibility check for machine turns. Test a restart and a failed write, queued input before the wait and a held Stop. Preserve the existing wait contract. |

**Start A1 and the A3 evidence review independently.** Check OpenCode,
Claude Code, Codex, Antigravity and generic ACP separately. Use the
[Antigravity observations](../research/lever-delegation.md#what-antigravity-proves)
as a starting point. Verify that the official CLI makes every Antigravity
Model call. Treat missing support as a separate piece per adapter.
A harness that can review need not be able to initiate a group. Support for
a specific roster is a separate claim from a working local delegation path.

### B. Make one child safe and visible

| Piece | Needs | Outcome and proof |
| --- | --- | --- |
| B1. Discover eligible targets | A3 | Add a read-only, project-aware eligibility query to the shared protocol and terminal. Report instance, Model, effort, access and an honest reason for ineligibility. Cover a disabled, removed or locked harness, missing sign-in, an empty catalog and incompatible access. Do not leak environment values. |
| B2. Control who may take work | B1 | Persist the delegation preference in Lever Settings, per-instance eligibility and project restrictions. Default to Whenever useful for enabled harnesses. Test Ask before delegating and Only when I ask, overrides and refresh. Only an explicit person action or authorized skill invocation supplies permission for the latter. If the client cannot prove that intent, require the person to confirm. |
| B3. Keep task history | A4 | Add the group and task records, store queries and a terminal history view together. Upgrade a populated schema-14 fixture, reopen it twice and refuse a newer schema. Existing ordinary threads have no parent. Rollback leaves no partial links. Use a store fixture for the first linked record. |
| B4. Show a child and its owner | B3 | Add task summaries to parent history and live events and the parent link to child metadata. Render one row in the drawer and terminal. Verify pagination, active work on an old turn, reconnect, duplicate events and no child transcript on a list watch. Keep native subagent rows unchanged. |
| B5. Stop and recover attached work | B4 | Extend Stop, global Stop, archive and startup reconciliation to attached tasks. Exercise stored parent and child links with existing test harnesses. An idle parent can stop its working child, a late answer cannot revive it and an unrelated thread continues. Refuse deletion while work is active. Test an archived parent and a removed child. |
| B6. Give one assignment from the terminal | A2, B2, B5 | Through the person socket, give one task from a selected parent turn. Check the caller, policy and quota. Commit the task, child and first turn together. Send the brief only after commit and verification of the live session's folder, Model, effort and effective access. Withhold the Crowbar bridge unless both its tool list and calls are restricted. Never update the last pick, call a title Model, inherit a share or silently substitute a target. Read the result in the parent record. Stop the child from either client. |

The delegation preference and harness rules both apply. Whenever useful
keeps any confirmation the harness requires. In this milestone, require
verified read-only access for every reviewer, including when the parent has
Full access. Today a [delegate gets its parent's access](../architecture.md#delegation-between-threads)
unless it is given less.

Use the smallest complete policy for the first launch. Allow one active
review per parent at B6 and up to three at C3. Reject excess work before
acceptance with a reason. Offer more capacity and queueing with resource
management. The initial caps are proposals for this rollout.

At B6 the person can ask for a second opinion and read it. The parent does
not yet wake automatically. Record that choice at acceptance so upgrading
to C1 cannot wake the parent for an earlier task. Keep the operation independent
of the future MCP spelling. A person may select an existing parent turn.
The bridge may only act for its own verified active turn.

### C. Bring the answer back

| Piece | Needs | Outcome and proof |
| --- | --- | --- |
| C1. Return one result | B6 | Add a distinct result origin and deliver one bounded answer or failure when the parent is free. Claim delivery with parent turn creation. Exercise a failed ending write, simultaneous queued input, an outliving native helper, Stop and crashes on either side of the claim. |
| C2. Delegate through the existing bridge | C1 | Offer discovery, submission, scoped result inspection and cancellation through the same Lever operations. Treat submission as changing. Validate the caller again after confirmation, reject stale sessions and nested review requests. Restrict reviewer tools at listing and execution. Prove a duplicate request returns the original receipt. |
| C3. Review in parallel | C2 | Admit a bounded list in one request. Preserve request order, schedule one return after all settle, keep individual results on partial failure and enforce capacity before launch. Test reverse completion order, one unavailable reviewer, a child Stop and a parent Stop. |
| C4. Follow a group in the drawer | C3 | Fold rows by group. Show the purpose, progress, elapsed time and requests. Hide attached children from the ordinary list while retaining their activity. Fold completed work unless the person expanded it or something needs attention. Test a mix of native and delegated work. |
| C5. Work beside a child | C4 | Reuse the child transcript and composer. Navigate with Back when narrow and show both when wide. Preserve focus, drafts and scroll position. A child's request is visible from the parent and answered against the child's ID. A follow-up after completion cannot alter a delivered answer. |
| C6. Run the council | C5, verified targets from A3 | Document the tools in the [delegation guide](../../base/desktop/skills/crowbaros/delegation.md). Give the council skill a CrowbarOS route using discovery and one submission. Test the prompt, individual results, synthesis and cancellation. Never override a person's skill or substitute a missing member. |

### What the person can see at each step

At B4 the terminal and drawer can inspect the same recorded relationship.
At B6 both clients must reach a live child and its requests through ordinary
thread navigation. C4 only removes a child from the top level once its parent
row can open it. C5 adds the side-by-side view. An older client must still
have a way to reach a child. Keep new metadata optional, test decoding old
records and check how earlier clients handle new events before emitting them.

### Acceptance and verification

- **Store and loop.** Use real temporary SQLite, [the fake harness factory](../../lever/tests/in_process/common/fake_harness.rs)
  and [socket tests](../../lever/tests/suite/). Inject failures at the
  [commit points](../research/lever-delegation.md#what-must-survive-a-restart).
  Assert observable prompts, replies, history and absence of duplicate work.
  A slow reviewer must not block another thread. Test disconnect and
  restart separately. No live sign-in is needed for these tests.
- **Clients.** Replay the same record in both clients and compare live
  activity with a fresh resume. Check Stop from an idle parent, per-child
  Stop, a change of parent harness, a disabled target, a yes that
  arrives after Stop, and a result too large for one message. A held group
  never creates a busy loop.
- **Real council.** With the requested harnesses and Models available, use
  a known revision, confirm three independent child sessions overlap and
  verify the selected Model and effort for each. Close and reopen the drawer.
  Inspect a child, confirm a single parent synthesis, then repeat with one
  child stopped. A simulated council proves the protocol only. Record an
  unavailable member as a gap in the live demonstration.
- **Per change.** Follow the [repository checks](../../AGENTS.md#checks) for
  touched crates and callers, including the architecture guardrails. Keep
  tests in the existing test targets. Check field reach on `Service` and
  `Store` and calls through their shared structs before adding state. Keep
  any necessary exceptions explicit in the pull request. Graphical captures
  and guest checks run only on request.

## After the first council

The [eight goals](lever-plan.md#eight-goals) span both the first council
and the work below. The [acceptance checks](lever-issues.md) break these
lines of work into issues and show where they fit the
[OS milestones](../VISION.md#what-we-build-first). The first council
uses local threads from milestone 4, existing desktop work from 6 and
a process group per thread from 8. It does not require the fleet.

| Capability | Builds on | First useful delivery, then the next pieces |
| --- | --- | --- |
| Reuse, promotion and handoff | B5, B6, C1 | Give a new task to an idle child without replacing earlier results. Detach a branch with its children, keeping its origin and removing the old parent's Stop authority. Let a compatible parent change harness while children work. Keep project history separate and offer a fresh start. |
| Coordination | C3, B5 | Name a group and stop it. Then support direct messages and a visible group discussion in collaborative work. Keep independent reviews separate. Add prerequisites for sequential work, reject cycles, hold failed dependents and bound automatic replies. Add nested delegation with configurable starting limits of three levels and eight active delegated threads per originating thread. |
| Roles and teams | C2, Agent's home, reuse for persistent members | Keep reusable human-readable roles and teams in the Agent's home. Offer researcher, implementer, reviewer and tester examples. Keep runtime history local. Add natural language, skills, a unified file and team picker, removable targets and team management in the composer (`@` for targets and files, `$` for skills, `/team` for the team). |
| Attention and resources | B5, C4 | Let the mark take the person to the waiting child. Add a machine-wide Activity view, process use, CPU and memory budgets per project. Queue excess work. Show reported cost separately from estimates. Pause admission first, then offer safe suspension where supported. |
| Recovery and evidence | C1, C3 | Resume one interrupted assignment or a group deliberately. Retry bounded transient failures only when safe. Link findings to observed revisions, changes, tests and captures. Show stale results, conflicts and known irreversible consequences. Keep history subject to deletion and retention choices. |
| Live workspaces | C5, OS milestone 6 | Visit a child's existing workspace from its row. Add visible-only previews and bring a window here. Preserve the person's priority over input and the compositor's share rules. Any new Fulcrum contract needs fixtures at both ends. |
| Shared work and copies | B5, OS milestone 8 | Warn about overlapping edits. Start separate writable copies from current work, including intended uncommitted changes. Support Git worktrees and plain folders. Compare alternatives in their workspaces. Integrate permitted, reversible, conflict-free changes with recovery points. Preserve other edits on selective undo and keep unique work during cleanup. |
| Fleet | B5, C1, OS milestone 7 | Resolve a target on a paired machine. Keep thread records and enforcement on their home machine. Handle disconnect, Stop and duplicate delivery before enabling remote groups. |

Keep the eight lines small. For example, the first workspace change is a
visit to an existing window. A live preview is a later change with its own
privacy and rendering tests. Each new capability gets its own acceptance
case before its first implementation issue.
