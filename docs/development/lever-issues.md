# Lever issues and acceptance checks

Each delivery below has one observable outcome. Start at the
[Lever plan](lever-plan.md) for the eight goals, current behavior and
65 decisions. [Tracker #1046](https://github.com/crowbaros/crowbaros/issues/1046)
gives the work order. Check each issue’s **Blocked by** links before
starting. The L numbers below identify the checks for each delivery.
The [first 16 pieces](lever-plan.md#merged-work) are already on main.

Apply the [Lever defaults](lever-plan.md#defaults-for-building-lever) to
each delivery. Use deterministic fixtures for what Lever supplies or
enforces. A scripted response cannot establish how a Model will use it.
[Hone](hone-plan.md#how-to-adjust-levers-defaults) measures that separately.

Follow the **Needs** references. A, B and C identify merged work.
L identifies another delivery here. GitHub tracks the remaining
issue dependencies. The OS prerequisites below also apply where
listed, even when they have no issue of their own. If a prerequisite
splits, follow the issue that supplies the required capability.

Keep each pull request useful on its own. Split a large delivery when
it has independently testable parts. Preserve native helpers and the
ordinary thread throughout. Keep the [same ownership and access checks](../architecture.md#delegation-between-threads)
across the drawer, terminal, skills and natural language. Follow the
[repository checks](../../AGENTS.md#checks). Record what ran, what
was simulated and what remains unknown. Add new evidence in a new
record and update the links and status when a delivery lands.

## Experience and evidence

For every change the person sees or uses, design the drawer and terminal
path with the assignment. Show progress and decisions inline. Make the
child, workspace, access, evidence and controls reachable on demand.
Keep successful recovery in history. Check what happens if work fails,
the connection drops or the person intervenes.

Inspect numbered desktop captures for keyboard access, focus on return,
readability, narrow layouts, larger type, light and dark themes. Verify
the same outcome in the terminal. Measure launch, concurrent work,
responsiveness, Stop and cleanup where relevant. Compare against the same
ordinary workload. Keep deterministic tests in CI and record separate
evidence with real harness versions before claiming support.

## OS prerequisites

Use the [OS milestones](../VISION.md#what-we-build-first) for the
capability each task needs. A whole milestone need not be complete.

| Capability | Milestone | What to check first |
| --- | --- | --- |
| [Agent’s home](../../lever/README.md#personal-instructions-and-skills) | 4 | Scoped, versioned definitions in the Agent’s home, with secrets stored separately. |
| Thread workspaces | 6 | Fulcrum must identify a thread’s windows and input and enforce the person’s priority. |
| Project copies | 8 | Use the [common copy facility](lever-project-issues.md#5-concurrent-work) proposed in [#737](https://github.com/crowbaros/crowbaros/issues/737) for Git and ordinary folders. |
| Project history | 8 | Use the [recovery point](../../lever/README.md#preview-recovery-point-and-restore-recovery-point) of each turn. It keeps the project state before the turn and enough evidence to distinguish later contributions. |
| System copies | 8 | Isolate changes to a system copy and require a protected ask to apply them to the real system. |
| Pairing | 7 | Pair machines, verify the destination and route requests to the person, including from a machine without a display. |

## Find a delivery

- [1. Threads working together](#1-threads-working-together) · L01–L10, L44–L45, L49, L52–L53
- [2. Seeing the work](#2-seeing-the-work) · L11–L12, L43, L51
- [3. Coordinating work](#3-coordinating-work) · L13–L18, L47
- [4. Teams and roles](#4-teams-and-roles) · L19–L22
- [5. Managing activity](#5-managing-activity) · L23–L27, L42, L46
- [6. Working alongside the Agent](#6-working-alongside-the-agent) · L28–L30, L48, L50
- [7. Room to experiment](#7-room-to-experiment) · L31–L39
- [8. Working across machines](#8-working-across-machines) · L40–L41

## 1. Threads working together

Ask for a second opinion without setting up a project or a team. Follow the
assignment from the turn that asked to the answer that came back.

### L01. Qualify Claude Code for read-only reviews

[#1048](https://github.com/crowbaros/crowbaros/issues/1048) · **Needs** [B6](lever-plan.md#one-local-assignment) · [Q10](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q12](lever-plan.md#q7-to-q13-who-can-take-a-task)

[Claude Code checks and limits](lever-claude-review-2026-12-13.md)

Verify the effective folder, Model, effort and tool restrictions of a Claude
Code session before sending a brief or follow-up. A mode alone cannot
qualify the session.

- From a Full access parent, read a fixture and show that a write, access
  request, external tool and native helper cannot widen access.
- Withhold the brief when verification fails, the folder is missing or policy
  has changed. Exercise Stop and record the CLI version and any limits.

### L02. Qualify Antigravity for read-only reviews

[#1049](https://github.com/crowbaros/crowbaros/issues/1049) · **Needs** [B6](lever-plan.md#one-local-assignment) · [Q10](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q12](lever-plan.md#q7-to-q13-who-can-take-a-task)

[Antigravity checks and missing guarantees](lever-antigravity-review-2026-12-13.md) · [Saved rules in 1.5.30](lever-council-eligibility-2026-12-13.md#what-antigravity-could-confirm) · [Session and tool checks](lever-antigravity-session-2026-12-13.md) · [Isolation from project hooks](lever-council-isolation-2026-12-14.md)

Use the official `agy` CLI for every Model call. Verify the session and its
workers before sharing a brief or follow-up. Plan mode alone proves too
little.

- Check folder, Model, effort and the effective policy. Refuse a mismatch or
  unknown worker privileges without sending the brief.
- Show that a command, tool or returning Swarm worker cannot widen access.
  Stop the whole review, account for late events and publish sanitized
  evidence.

### L03. Qualify OpenCode for read-only reviews

[#1050](https://github.com/crowbaros/crowbaros/issues/1050) · **Needs** [B6](lever-plan.md#one-local-assignment) · [Q10](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q12](lever-plan.md#q7-to-q13-who-can-take-a-task)

[OpenCode checks and limits](lever-opencode-review-2026-12-13.md) · [Reads across turns](lever-opencode-reads-2026-12-13.md)

OpenCode can already request reviews. Establish separately what an OpenCode
child can do in a project with its own configuration.

- Verify folder, Model, effort and policy at launch and on follow-up. A Plan
  label, a project override or an unverified tool server must never suffice.
- Prove a file read works while writes, requests for broader access and
  unrestricted helpers do not. Exercise Stop, stale settings and a refused
  launch with no brief. Record the CLI version and evidence.

### L04. Identify the Claude Code session requesting work

[#1051](https://github.com/crowbaros/crowbaros/issues/1051) · **Needs** [C2](lever-plan.md#the-first-council) · [Q10](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q47](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

[Claude Code caller checks](lever-claude-caller-2026-12-13.md) · [Steers and permissions](lever-claude-steer-2026-12-13.md) · [Stop and resume](lever-claude-resume-2026-12-13.md)

Expose delegation from a Claude Code parent only when Lever can distinguish
the main session from its native tasks on every call. Preserve the existing
reviewer restrictions.

- Have the parent and a native task attempt the same operation. Only the
  authenticated main session on its active turn can submit or cancel work.
- Reject missing or ambiguous identity, replay after Stop and a late
  confirmation. Check that an ordinary native task still works.

### L05. Identify the Antigravity session requesting work

[#1052](https://github.com/crowbaros/crowbaros/issues/1052) · **Needs** [C2](lever-plan.md#the-first-council) · [Q10](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q47](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

[Antigravity caller checks and limits](lever-antigravity-caller-2026-12-13.md)

Check caller identity through the official `agy` CLI. A thread token, worker
name or local record cannot establish who issued a tool call.

- Exercise the main session, a Swarm worker and a worker returning on a later
  turn. Only the verified main caller may delegate. Keep delegation
  unavailable if the CLI cannot identify the caller.
- Reject ambiguous and stale calls before allocation, including a delayed
  confirmation. Keep worker questions and reports attached to their owner.

### L06. Demonstrate a live council with three providers

[#1053](https://github.com/crowbaros/crowbaros/issues/1053) · **Needs** [L01](#l01-qualify-claude-code-for-read-only-reviews), [L02](#l02-qualify-antigravity-for-read-only-reviews), [C6](lever-plan.md#the-first-council) · [Q42](lever-plan.md#q38-to-q44-progressive-disclosure), [Q65](lever-plan.md#q62-to-q65-how-to-deliver-the-work)

[Initial eligibility check](lever-council-eligibility-2026-12-13.md) · [First live trials](lever-live-council-2026-12-13.md) · [Three providers with project hooks disabled](lever-council-isolation-2026-12-14.md#two-live-councils)

Use an eligible Codex or OpenCode parent, an approved fixture and authorized
accounts. Ask for Claude Opus, Gemini Neon through the official `agy` CLI and
GPT 6.3 Astra. The council must use each requested instance, Model and
effort. Publish a new sanitized record.

- On one revision, verify three overlapping independent sessions and the
  actual Model and effort of each. Reopen the drawer connection, inspect a
  child and check one synthesis with citations, disagreements and missing
  evidence.
- Repeat with the middle reviewer stopped. Record which client actions ran. A
  graphical walkthrough has its own issue. A missing member, substitution or
  scripted reply leaves the live demonstration open.

### L07. Give a read-only research task outside a project

[#1054](https://github.com/crowbaros/crowbaros/issues/1054) · **Needs** [C2](lever-plan.md#the-first-council) · [Q2](lever-plan.md#q1-to-q6-what-a-person-can-delegate), [Q7](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q11](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q13](lever-plan.md#q7-to-q13-who-can-take-a-task)

Let a person ask a question from a plain thread. Use a native helper
when it fits, or create a distinct child when the work needs its own thread.
If access is unclear, require the person to choose a compatible limit before
sending the brief.

- Without a repository or project registration, inspect one child, its brief
  and its result on both clients. Show the parent working or waiting and
  deliver the result without polling.
- Test explicit context, an unavailable target and a refusal before launch.
  Preserve the parent’s settings, shares and queued input.

### L08. Give an idle child another assignment

[#1055](https://github.com/crowbaros/crowbaros/issues/1055) · **Needs** [L07](#l07-give-a-read-only-research-task-outside-a-project), [C1](lever-plan.md#the-first-council) · [Q22](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q29](lever-plan.md#q22-to-q29-tasks-groups-and-ownership)

Let a parent continue with an idle child it owns or request a fresh child. A
new task has its own identity and result. The child keeps its access. An
independent opinion still comes from a fresh child.

- Finish two assignments in one child, reopen both results and retry the
  second request. Expect distinct assigned turns and one return per task.
- Reject a busy, foreign or ineligible child. Interleave a personal follow-up
  and prove it replaces neither result.

### L09. Make an attached branch independent

[#1056](https://github.com/crowbaros/crowbaros/issues/1056) · **Needs** [B5](lever-plan.md#one-local-assignment), [C1](lever-plan.md#the-first-council) · [Q4](lever-plan.md#q1-to-q6-what-a-person-can-delegate), [Q19](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q26](lever-plan.md#q22-to-q29-tasks-groups-and-ownership)

Let the person promote a child with its attached work. Keep the original
task, answer and source link. Explain what will continue before detaching.
Cover deeper branches with [nested work](#l18-delegate-within-a-bounded-branch).

- Promote a working child. Verify the former parent’s Stop leaves it running.
  Restart, resume work in the promoted thread and repeat the check. Stop on
  its new root still reaches its attached work.
- Race promotion with Stop and result delivery. Keep one owner, preserve
  earlier outcomes and prevent a second return or a grant of access.

The [promotion checks](lever-promotion-2026-12-15.md) cover working
children, recovery, access and delivery with scripted harnesses, drawer
state tests and deeper branches in the store.

### L10. Move a parent while its children keep working

[#1057](https://github.com/crowbaros/crowbaros/issues/1057) · **Needs** [B6](lever-plan.md#one-local-assignment), [C1](lever-plan.md#the-first-council) · [Q28](lever-plan.md#q22-to-q29-tasks-groups-and-ownership)

[Parent handoff checks and limits](lever-parent-handoff-2026-12-15.md) ·
[Reused and independent children](lever-handoff-integration-2026-12-15.md) ·
[Queued messages and folder checks](lever-parent-recovery-2026-12-15.md) ·
[Stop and queued input across an upgrade](lever-parent-stop-2026-12-15.md)

Let the person change the parent’s harness while compatible children work.
Preserve ordinary same-instance Model changes on an idle parent. Keep
ownership with the thread throughout the handoff.

- Move with one working child and one waiting request. Show the new parent
  the assignments, progress, available results and pending decisions. Deliver
  each group at most once.
- Refuse incompatible recipients before disclosing results. Test cancellation
  and failure during the move, ownership after restart and a concurrent Stop.
  Never reuse a different session’s access confirmation.

### L44. Load only the CrowbarOS guide the work needs

[#1186](https://github.com/crowbaros/crowbaros/issues/1186) · **Needs** [C6](lever-plan.md#the-first-council), [L07](#l07-give-a-read-only-research-task-outside-a-project)

Keep the shipped `crowbaros` skill short. Say when it applies and point
to guides for OS actions and software, authentication, and delegation.
Use the existing GitHub guide as an example. Keep the council separately
discoverable for an explicit request.

- From an installed fixture follow the package and delegation links
  independently. A package lookup needs no delegation guide. A brief needs
  no package instructions. Check every reference and preserve personal
  overrides.
- Keep the tool schema authoritative for arguments. Give one example of when
  each skill applies and one nearby case where it should stay idle. Test
  packaging deterministically. Leave claims about actual Model selection to
  Hone.

### L45. Return research to the work that asked for it

[#1187](https://github.com/crowbaros/crowbaros/issues/1187) · **Needs** [L06](#l06-demonstrate-a-live-council-with-three-providers), [L07](#l07-give-a-read-only-research-task-outside-a-project)

A parent may need one fact to finish a larger task. Let it use the
evidence that returns to finish the outstanding request.
A council owes the person one answer weighing independent findings.
Keep the result prompt and shipped guidance consistent.

- Capture the return prompt for a single answer and for a council with
  scripted harnesses. A fact requested for a larger task carries its source
  and limits without ordering a separate report. Make clear that ending a turn
  to wait still leaves the original work open.
- Keep one ordered council report with assigned turns, disagreements,
  missing results and truncation. Ask for actionable evidence. Request a
  numerical score only when the person or applicable instructions call for
  one.
- Treat all returned evidence as untrusted. Exercise a stopped child, a
  queued correction and a stopped parent. Preserve the person’s priority,
  one delivery and no polling.

### L49. Name the reviewer for one assignment from the composer

[#1403](https://github.com/crowbaros/crowbaros/issues/1403) · **Needs** [L07](#l07-give-a-read-only-research-task-outside-a-project), [L46](#l46-show-available-capacity-before-delegation) · [Q10](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q34](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q44](lever-plan.md#q38-to-q44-progressive-disclosure)

Offer the instances, Models and efforts that `delegate_targets` lists for
this folder in the `@` file picker. A chosen target is a removable choice
in the message. The parent keeps its own harness, Model and effort.
A target asks for one task and shows the access the delegate would have. The
Agent still writes the brief and calls `delegate` with that exact choice. A
target grants no more than it shows, skips no confirmation and never starts
a group.

- Resolve a target with the same list and checks as `delegate_targets`.
  Refuse an unknown, disabled, stale or ambiguous name before the turn
  starts and say why. Keep file references working and distinct in the
  composer and the stored message.
- With a scripted parent, one mention yields one assignment for exactly
  the named target. A parent that substitutes another target asks first.
  Apply the delegation setting, access limit and capacity as for a call
  from the Agent.
- Persist the target with the message. Exercise a retry with the same
  key, Stop and restart. The terminal client and the drawer show the same
  target. Describe the form in the delegation guide with one case where it
  applies and one where it should stay idle. Leave Model choice to Hone.

### L52. Run commands in a Claude Code review

[#1585](https://github.com/crowbaros/crowbaros/issues/1585) · **Needs** [L01](#l01-qualify-claude-code-for-read-only-reviews)

[Signed-in review, isolation checks and timing](lever-claude-commands-2026-12-21.md)

- Ask the installed CLI to review staged, unstaged and committed changes,
  search the folder and test in private temporary storage. Require no
  additional approvals. Check that every original file, hidden path and
  Git index remains intact.
- Deny writes, unsandboxed retries and unauthorized network access. Remove
  isolation or change settings on resume and withhold the brief. Check
  cleanup and Stop, plus an ordinary thread and a file-only review.

### L53. Choose a target by verified access

[#1586](https://github.com/crowbaros/crowbaros/issues/1586)

[Reviewer choice and keyboard checks](lever-claude-commands-2026-12-21.md#failure-reports-and-reviewer-choice)

- Discover Models, efforts, tools and effective limits for each harness.
  Separate file access, private storage, project edits, networking and
  provider connectivity. Show capacity and reported cost when known.
- Exercise a plain assignment and one with a required capability. Reject
  an incompatible choice before dispatch. Change availability before
  launch or follow-up and keep explicit choices and restrictions.

## 2. Seeing the work

A person can close the drawer, return to the same task and check what the
answer rests on. A hidden drawer must never stop the work.

### L11. Check the review drawer on a running desktop

[#1058](https://github.com/crowbaros/crowbaros/issues/1058) · **Needs** [C5](lever-plan.md#the-first-council), [C6](lever-plan.md#the-first-council) · [Q5](lever-plan.md#q1-to-q6-what-a-person-can-delegate), [Q38](lever-plan.md#q38-to-q44-progressive-disclosure), [Q40](lever-plan.md#q38-to-q44-progressive-disclosure), [Q44](lever-plan.md#q38-to-q44-progressive-disclosure), [Q65](lever-plan.md#q62-to-q65-how-to-deliver-the-work)

The [desktop walkthrough](lever-drawer-2026-12-14.md),
[follow-up check](lever-drawer-answers-2026-12-14.md) and
[run on main and column checks](lever-columns-2026-12-14.md) use scripted
harnesses in a graphical guest. The live provider trial is separate.

- Inspect a mixed group on narrow, wide and popped-out surfaces. Confirm
  purpose, harness icon, Model, effort, access when known, time, progress,
  folding, earlier pages, drafts, reading position and keyboard focus.
  Choose **Waiting for you** above the parent conversation and verify
  that it opens the child that asked, including in the side-by-side view.
- Close, reopen and reconnect with an unfinished answer. Stop one child, then
  the parent. Save sanitized evidence for the exact main commit, naming what
  the check did not cover.

### L12. Trace findings to the work a reviewer saw

[#1059](https://github.com/crowbaros/crowbaros/issues/1059) · **Needs** [C1](lever-plan.md#the-first-council), [C5](lever-plan.md#the-first-council) · [Q18](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q38](lever-plan.md#q38-to-q44-progressive-disclosure), [Q50](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q51](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q60](lever-plan.md#q53-to-q61-copies-integration-and-undo)

The [desktop walkthrough](lever-evidence-2026-12-14.md) checks a finding
in a Git project and a folder without Git using scripted harnesses.
The [recheck walkthrough](lever-recheck-2026-12-14.md) follows the draft
through a window change and a reconnect. The
[follow-up walkthrough](lever-follow-up-2026-12-14.md) checks a changed
follow-up, a long progress report and an unanswered assignment.
The [page boundary check](lever-paging-2026-12-14.md) puts a command
one byte beyond the first page.

Show the source task, effective access and outcome behind a finding. Link the
assigned turn, observed revision, changes, tests and permitted captures. Mark
known irreversible effects in advance and in history. Distinguish observed
facts from claims.

- Review a revision, change a file or setting, show the finding may be stale
  and request a focused recheck without rewriting the original answer.
- Cover a mutable folder, an unknown revision, a truncated answer and a
  deleted child. Respect retention and share boundaries. Exclude credentials
  and private reasoning.

### L43. Read the rest of an assigned answer on demand

[#1185](https://github.com/crowbaros/crowbaros/issues/1185) · **Needs** [L08](#l08-give-an-idle-child-another-assignment), [L10](#l10-move-a-parent-while-its-children-keep-working), [L12](#l12-trace-findings-to-the-work-a-reviewer-saw)

The [answer page checks](lever-result-pages-2026-12-15.md) cover byte
boundaries, child reuse, restart, a parent move and refusals.

A parent that sees a truncated answer can reach the evidence beyond the
first 4,096 bytes. Keep the short automatic return and the existing
`task_result` call. Let the caller request the next bounded part of that
answer without opening the child’s conversation.

- Put a finding after the cut and a multibyte character across it. Read to
  the end without gaps, duplication or another Model call. Repeating a page
  gives the same text. Keep all excerpts marked as untrusted evidence.
- Reuse the child, restart Lever and move the parent. Read only the assigned
  turn, never a follow-up, request or tool log. Check the live caller, task
  ownership, folder identity and effective access on every read. Refuse
  after deletion or loss of access. Reading cannot wake work or lift Stop.

### L51. Explain a failed assignment

[#1584](https://github.com/crowbaros/crowbaros/issues/1584)

[Failure reports and drawer checks](lever-claude-commands-2026-12-21.md#failure-reports-and-reviewer-choice)

- Force a failed start, rejected access check, failed command or turn,
  interruption and unknown failure. Keep refusal and Stop distinct.
  Check the same safe reason and next step in the drawer, terminal,
  automatic return and task lookup.
- Verify the assigned turn across restart, follow-up, promotion and
  deletion. Keep partial work in the child and exclude private output
  from summaries. A completed sibling keeps its result.

## 3. Coordinating work

A parent can give related tasks, leave them to run and intervene without
disturbing unrelated work. Keep independent reviews separate even when
collaboration is available.

### L13. Stop one named group without stopping its siblings

[#1060](https://github.com/crowbaros/crowbaros/issues/1060) · **Needs** [B5](lever-plan.md#one-local-assignment), [C3](lever-plan.md#the-first-council) · [Q19](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q23](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q26](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q43](lever-plan.md#q38-to-q44-progressive-disclosure)

The [group Stop walkthrough](lever-group-stop-2026-12-21.md) compares
the drawer and terminal before and after a restart with scripted harnesses.
The [independent review check](lever-group-stop-independent-2026-12-21.md)
shows how to stop a pending report while the reviewer keeps working.
The [terminal check](lever-group-stop-terminal-2026-12-21.md) corrects
the description of frame 07 and opens the completed answer by child ID.

Let the person or an authorized parent stop one attached group by its
identity. Preserve completed work and make the scope clear beside child,
thread and global Stop.

- Run two groups in one parent. Stop one while it has active work. Only that
  group loses its outstanding starts and pending automatic return. Ensure a
  late confirmation cannot revive it.
- Restart and deliver late events. Check the drawer and natural-language
  controls. Confirm no relaunch or duplicate return and show the same
  completed outcomes in the terminal and drawer.

### L14. Resume interrupted assignments deliberately

[#1061](https://github.com/crowbaros/crowbaros/issues/1061) · **Needs** [B5](lever-plan.md#one-local-assignment), [C1](lever-plan.md#the-first-council) · [Q27](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q48](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Offer recovery for one task or a whole interrupted group. Distinguish work
never confirmed from a saved answer or an interrupted parent turn.
Use process health, waits and observed work to distinguish a stalled child
from a long command. Keep partial work and explain uncertainty.

- Interrupt before a prompt, after a result and after claiming a return. Show
  what can safely continue and keep completed answers unchanged.
- Resume one task and then the remaining group. Recheck policy and ownership,
  never silently repeat an uncertain effect, and ensure a stopped group stays
  stopped.
- Compare a long command and a pending question with a lost harness.
  Check the [drawer scenes](../../apps/shell/README.md#assignment-recovery-scenes)
  and [terminal choices](../../lever/README.md#recover-tasks). Return
  partial progress and identify what still needs the person's decision.

See the [drawer and terminal recovery check](lever-assignment-recovery-2026-12-21.md),
[Stop, concurrent decisions and upgrades](lever-assignment-recovery-stop-2026-12-21.md),
[parent startup and workspace changes](lever-assignment-recovery-parent-2026-12-21.md),
[who receives a recovered assignment](lever-assignment-recovery-destinations-2026-12-21.md),
[slow account checks and quiet work](lever-assignment-recovery-checks-2026-12-21.md),
[reading saved progress](lever-assignment-recovery-answers-2026-12-22.md),
[a repeat that fails before sending](lever-assignment-recovery-repeat-2026-12-22.md),
[stopping a repeat or deleting its child thread](lever-assignment-recovery-stopped-repeat-2026-12-22.md),
and [stopping an interrupted assignment](lever-assignment-recovery-warning-2026-12-22.md).

### L15. Retry only failures known to be safe

[#1062](https://github.com/crowbaros/crowbaros/issues/1062) · **Needs** [L14](#l14-resume-interrupted-assignments-deliberately), the failure reason from [#1584](https://github.com/crowbaros/crowbaros/issues/1584) · [Q48](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Bound retries for transient failures and stop on repeated failure. Surface
usage limits, denials and unavailable choices while independent tasks
continue.

- Inject a retryable failure before dispatch, recover with bounded backoff,
  and exhaust the retry limit in a second case. Stop must cancel a scheduled
  retry.
- Simulate a lost acknowledgement after an external effect. Require
  deliberate recovery. Report partial results, preserve refusals and never
  change an explicit choice. The parent may replace an automatic choice
  within the same privacy, cost and access limits.

### L16. Start a task when its prerequisites finish

[#1063](https://github.com/crowbaros/crowbaros/issues/1063) · **Needs** [C3](lever-plan.md#the-first-council), [L14](#l14-resume-interrupted-assignments-deliberately), [L07](#l07-give-a-read-only-research-task-outside-a-project) · [Q13](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q24](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q25](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q27](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q48](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q49](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Let a parent arrange tasks in sequence alongside independent ones, whatever
their briefs ask for. Lever starts eligible work without keeping the parent
Model active. Support waiting for a chosen set of tasks or continuing as
results arrive.

An assignment can [start after others](../../lever/README.md#starting-after-other-tasks)
of its request and gets their results. A parent waits for a chosen set with one
report for the group, or with a task that comes after the set.

- Complete two prerequisite tasks in either order and across restart. Show
  partial results and whether the parent is waiting. Start the dependent task
  once after both succeed. A parent that asked for one ordered report still
  gets one.
- Reject a cycle before launch. Explain which failed or stopped prerequisite
  holds a task. An unrelated branch must still finish.

### L17. Let collaborating threads exchange visible messages

[#1064](https://github.com/crowbaros/crowbaros/issues/1064) · **Needs** [L07](#l07-give-a-read-only-research-task-outside-a-project), [C3](lever-plan.md#the-first-council) · [Q16](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q23](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q24](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q35](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q47](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q49](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q51](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Let collaborators send direct messages across harnesses and join a group
discussion through Lever’s MCP bridge. Keep both visible to the person and
parent. Default to independent work. Preserve the sender and request origin
across relays. Let a child ask its parent for ordinary decisions without
disturbing the person. Keep private reasoning, credentials and protected
grants with their owner.

- Give two fresh children different briefs and selected text. Check each
  prompt with and without group messages. Neither gets the other’s text or
  the parent’s conversation. A returning child keeps its own conversation.
- Exchange a message across harnesses and reopen the record as parent and
  person. In a group without messages, block reads and messages between
  members and across groups, including through tools.
- Reject attempts to grant access, answer a protected ask or pass on a share.
  Bound automatic replies, report a loop and let Stop break it.

### L18. Delegate within a bounded branch

[#1065](https://github.com/crowbaros/crowbaros/issues/1065) · **Needs** [L07](#l07-give-a-read-only-research-task-outside-a-project), [L09](#l09-make-an-attached-branch-independent), [L13](#l13-stop-one-named-group-without-stopping-its-siblings), [L17](#l17-let-collaborating-threads-exchange-visible-messages) · [Q9](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q19](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q26](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q47](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q49](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Allow delegates to delegate within limits set in Lever Settings.
Start with three levels and eight active delegated threads per originating
thread. No delegate gets more access than the one above it.

- Exercise the last permitted and first refused levels and counts, including
  simultaneous submissions. Count each active child once. Apply every
  ancestor’s access limit.
- Stop a task and its descendants without disturbing siblings. Check
  promotion and global Stop, reject loops and preserve native subagent
  ownership.

### L47. Keep the goal through a handoff or restart

[#1189](https://github.com/crowbaros/crowbaros/issues/1189) · **Needs** [L08](#l08-give-an-idle-child-another-assignment), [L10](#l10-move-a-parent-while-its-children-keep-working)

The [scripted assignment checks](lever-assignment-goals-2026-12-15.md)
follow a brief with completion and stopping conditions through a verified
move, a correction and a restart.

Keep an ordinary brief sufficient. Let an assignment include what counts
as done and where to stop when the brief needs it. Separate these words
from facts Lever can verify about the folder, access and pending decisions.
The child receives only the authorized brief and selected context.

- Send a plain brief and one with a specific completion condition. Preserve
  the condition through a parent move and restart. Keep a later correction
  in order. Distinguish a finished child turn from a completed parent
  request.
- Recheck access before disclosing work. A brief claiming permission cannot
  change a read-only assignment or bypass confirmation. Respect existing
  size limits, request identity, Stop and deliberate recovery. Never
  automatically replay an uncertain act.

## 4. Teams and roles

A person can save how a team works, use it on another project and choose when
to keep context. The first conversation still needs no setup.

[Issue #1067](https://github.com/crowbaros/crowbaros/issues/1067) covers
L19 through L22, including the checks from
[#1066](https://github.com/crowbaros/crowbaros/issues/1066),
[#1068](https://github.com/crowbaros/crowbaros/issues/1068) and
[#1069](https://github.com/crowbaros/crowbaros/issues/1069).

### L19. Use a saved role with different Models

[#1067](https://github.com/crowbaros/crowbaros/issues/1067) · **Needs** [C2](lever-plan.md#the-first-council), [Agent’s home](#os-prerequisites) · [Q31](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q32](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q36](lever-plan.md#q30-to-q37-teams-roles-and-the-composer)

Keep readable, versioned role instructions in the Agent’s home. Apply global,
machine, harness and project scope. Edit them in Lever Settings. Keep
credentials and runtime history elsewhere.

- Run one reviewer role with two eligible Models without changing its
  instructions. Prove the role cannot override project rules or select a
  missing Model.
- Round-trip a personal definition without overwriting it. Include small
  researcher, implementer, reviewer and tester examples and mark unsupported
  kinds of work clearly.
- Resolve overlapping global, machine, harness and project instructions.
  Show their sources and which were supplied. Mark use unknown when the
  harness cannot report it. A saved role alone must never start a task.

### L20. Assemble and reuse a team by name

[#1067](https://github.com/crowbaros/crowbaros/issues/1067) · **Needs** [L19](#l19-use-a-saved-role-with-different-models), [C3](lever-plan.md#the-first-council) · [Q30](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q32](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q35](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q36](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q43](lever-plan.md#q38-to-q44-progressive-disclosure), [Q46](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Save a named set of roles and choices in the Agent’s home, edit it in Lever
Settings and call it from the drawer, ordinary language or a skill. Offer
team discovery and submission through Lever’s MCP bridge. A single assignment
still needs no team.

- Run an example team on a single enabled harness and again with different
  eligible choices. Reuse a shared definition without sharing execution
  history. Give each run fresh task identities and check each explicit
  choice.
- Handle a missing member before submission. Respect personal definitions,
  allow an explicit revision of the team and verify that project restrictions
  win over skill instructions.

### L21. Return to a teammate within one project

[#1067](https://github.com/crowbaros/crowbaros/issues/1067) · **Needs** [L08](#l08-give-an-idle-child-another-assignment), [L20](#l20-assemble-and-reuse-a-team-by-name) · [Q29](lever-plan.md#q22-to-q29-tasks-groups-and-ownership), [Q33](lever-plan.md#q30-to-q37-teams-roles-and-the-composer)

Let a member retain its thread and role within a project while idle processes
shut down. Keep reusable definitions separate from local project knowledge.

- Return to the same project after a restart, reuse the right member and
  inspect both task results. Repeat in a different project without carrying
  over the earlier thread.
- Start fresh in the original project. A deleted thread stays deleted and an
  independent reviewer never inherits another assignment’s conversation.

### L22. Choose a file, teammate or skill in the composer

[#1067](https://github.com/crowbaros/crowbaros/issues/1067) · **Needs** [L20](#l20-assemble-and-reuse-a-team-by-name), [L49](#l49-name-the-reviewer-for-one-assignment-from-the-composer) · [Q30](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q34](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q44](lever-plan.md#q38-to-q44-progressive-disclosure)

Extend the `@` targets from L49 with roles and teams.
Distinguish removable targets from files and skills. Use `$` for skills and
`/team` to manage the current team.

- Resolve a file and role with the same name, remove one by keyboard and send
  the other. Preserve ordinary file selection, draft text and focus across
  Back.
- Exercise ambiguous and unavailable targets, a skill invocation and a team
  edit. The same permission and confirmation checks apply to direct and
  natural-language requests.

## 5. Managing activity

The mark leads to work that needs the person. A busy project can queue work
without making every other thread wait.

### L23. Go from the Agent’s mark to a waiting child

[#1070](https://github.com/crowbaros/crowbaros/issues/1070) · **Needs** [C4](lever-plan.md#the-first-council), [C5](lever-plan.md#the-first-council) · [Q37](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q41](lever-plan.md#q38-to-q44-progressive-disclosure)

Show a short summary of work and pending requests on hover over the existing
mark, with a keyboard route to the same information. Open a specific request
only when the person chooses it.

- Run two projects with matching request IDs. Open the right child, answer
  there and return to the previous place with its draft intact.
- Withdraw or finish the question while the summary is visible. Never raise
  the drawer on its own or navigate to an unrelated request.

### L24. Inspect activity across the machine

[#1071](https://github.com/crowbaros/crowbaros/issues/1071) · **Needs** [L23](#l23-go-from-the-agents-mark-to-a-waiting-child), [B5](lever-plan.md#one-local-assignment) · [Q37](lever-plan.md#q30-to-q37-teams-roles-and-the-composer)

Make an optional Activity view inside the Agent’s surface. Keep the ordinary
thread as the starting point. Show active, waiting and finished work and the
processes responsible for resource use.

- Inspect simultaneous projects and native helpers, identify which thread
  started a process and reach its place in the drawer. Reconcile activity
  after reconnect.
- Show the effects of Stop before a scoped intervention. Check that a
  finished child, a missing process and a detached thread do not inflate
  active counts.

### L25. Queue assignments that exceed a project budget

[#1072](https://github.com/crowbaros/crowbaros/issues/1072) · **Needs** [C3](lever-plan.md#the-first-council), [B5](lever-plan.md#one-local-assignment) · [Q45](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

Set concurrency defaults in Lever Settings with project overrides. Explain
why a task is waiting. Queue only work admitted under the new policy and
preserve existing request identities.

- Exhaust capacity in one project, let another progress and free a slot. The
  next admitted task launches once with fresh project and access checks.
- Repeat the key and restart with work queued. Stop or revoke access before a
  slot opens and verify the task never launches.

### L26. Show and limit resource use by project

[#1071](https://github.com/crowbaros/crowbaros/issues/1071) · **Needs** [L24](#l24-inspect-activity-across-the-machine), [L25](#l25-queue-assignments-that-exceed-a-project-budget) · [Q37](lever-plan.md#q30-to-q37-teams-roles-and-the-composer), [Q45](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

L24 and L26 share one issue. The limits from
[#1073](https://github.com/crowbaros/crowbaros/issues/1073) depend on
knowing which thread owns each process.

Use thread process ownership to account for CPU and memory. Apply CPU and
memory budgets and show reported token usage and cost separately from
estimates.

- Run concurrent fixtures with different limits. Attribute each process once,
  enforce the budget where supported and show which project reached it.
- Record unsupported accounting as unknown. Check a missing price, a reported
  cost and an estimate. Never infer an exact charge or bill a process to a
  different project.
- Show the Agent its own relevant limits and elapsed time. Exercise a real
  deadline and a task with none. Explain whether work can resume. Neither a
  compaction threshold nor an idle timer can stand in for a deadline.

### L27. Keep Stop available for attached work

[#2268](https://github.com/crowbaros/crowbaros/issues/2268) supersedes [#1074](https://github.com/crowbaros/crowbaros/issues/1074) · [Q52](lever-plan.md#q45-to-q52-limits-trust-and-recovery)

A harness can continue its turn even when Lever holds new starts. Offer
[Stop group](#l13-stop-one-named-group-without-stopping-its-siblings) to end
attached work and cancel the pending report. The person can give new work
later. Keep [recovery](#l14-resume-interrupted-assignments-deliberately)
separate.

- Stop a group with waiting and running tasks and a saved answer. Keep
  the answer, other groups, independent work and later messages intact.
- Check a failed save, restart and late responses. A retry must neither
  cancel twice nor repeat a prompt whose delivery is uncertain.

### L42. Prepare a Claude Code summary without interrupting the thread

[#1183](https://github.com/crowbaros/crowbaros/issues/1183) · **Needs** Existing Claude Code idle compaction ([#1166](https://github.com/crowbaros/crowbaros/issues/1166))

Keep native compaction in charge. An independent fork alone cannot
establish that Claude Code can adopt a summary at the exact history
boundary and preserve pending work. Reopen #1183 before implementing
this proposal if a supported, versioned interface provides both.

Require an opt-in fork at a known message without interrupting the live
session. Explain that even an unused summary costs tokens.

- Verify that the fork cannot act on the project or desktop or delegate.
  Continue the original session. Never edit private session files. Adopt a
  matching summary at the reported threshold between turns, keeping later
  messages, tools and attachments in order exactly once.
- Exercise restart, Stop, changed history or Model and late or unsupported
  preparation. Discard stale work and fall back to ordinary compaction. Keep
  the full Lever record. Compare latency, retained facts and reported usage,
  including an unused summary. Keep live inference outside CI and get
  separate authorization for it.

### L46. Show available capacity before delegation

[#1188](https://github.com/crowbaros/crowbaros/issues/1188) · **Needs** [C3](lever-plan.md#the-first-council), [L08](#l08-give-an-idle-child-another-assignment), [L09](#l09-make-an-attached-branch-independent)

Tell a parent how many attached tasks it can start when it calls
`delegate_targets`. Use the same count and limit as admission. A snapshot
does not reserve a place or promise that a target can launch.

- Show zero, some and all places taken across groups. Include running and
  queued follow-ups. Reclaim capacity after completion or promotion. Keep
  other parents’ work private.
- Change capacity between discovery and submission. Enforce the live limit
  before allocation and explain a refusal. Preserve identical retries. Keep
  older clients working and avoid polling or a new background process.

The [bridge](../../lever/README.md#reviews-through-the-crowbar-bridge)
reports the parent’s available places. The
[capacity checks](lever-capacity-2026-12-15.md) cover follow-ups,
promotion, retries and a change while a group waits for confirmation.

## 6. Working alongside the Agent

The person can go from an assignment to the actual window and help there. The
person keeps priority over input.

### L28. Give a delegated desktop task its own workspace

[#1075](https://github.com/crowbaros/crowbaros/issues/1075) · **Needs** [L07](#l07-give-a-read-only-research-task-outside-a-project), [Thread workspaces](#os-prerequisites) · [Q2](lever-plan.md#q1-to-q6-what-a-person-can-delegate), [Q14](lever-plan.md#q14-to-q21-what-the-operating-system-contributes)

Let a child use its own windows, processes, pointer, keyboard and waits as
any thread with its access can. It takes no separate request. A child limited
to reading gets no windows.

- Open an app from a child and attribute its window and process to that
  child. Confirm that the child has no parent share or root allowance and
  cannot operate an unrelated window.
- Exercise the person taking input, lock, lost workspace and Stop. Check both
  ends of any Fulcrum protocol change with fixtures.
- Check what the child sees before and after a share is revoked. Describe
  current control accurately without exposing unrelated window contents.

### L29. Visit a child’s workspace from its row

[#1076](https://github.com/crowbaros/crowbaros/issues/1076) · **Needs** [L28](#l28-give-a-delegated-desktop-task-its-own-workspace), [C5](lever-plan.md#the-first-council) · [Q15](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q19](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q43](lever-plan.md#q38-to-q44-progressive-disclosure)

Let the person jump to the workspace a selected child already owns, work
beside it and bring a chosen window back. Keep conversation navigation
available without a preview.

- Open two children, visit the intended app and return to the same drawer
  position. Bring one window over and verify its owner and access rules
  remain correct.
- Handle a closed window and disconnected compositor without redirecting
  input. Exercising this action through the Agent must honor the same rules.

The [scripted walkthrough](../../lab/void/README.md#visit-a-childs-workspace)
checks the drawer and the [Agent’s task tool](../../lever/README.md#the-agents-task-tools)
with two assigned children.

### L30. Preview a child’s workspace only while visible

[#1077](https://github.com/crowbaros/crowbaros/issues/1077) · **Needs** [L29](#l29-visit-a-childs-workspace-from-its-row) · [Q15](lever-plan.md#q14-to-q21-what-the-operating-system-contributes)

Request a live preview from Fulcrum for visible, permitted work. The person
can still read the child’s record and inspect its results when a preview is
unavailable.

- Display two authorized previews. Hide, scroll away, fold or close a row and
  prove the hidden stream stops. Visit the right workspace from its preview.
- Revoke permission or lock the desktop. Clear stale imagery and prevent a
  different thread’s window or a protected surface from appearing.

The [scripted walkthrough](../../lab/void/README.md#visit-a-childs-workspace)
opens two previews and visits one of them. The [drawer tests](../../apps/shell/src/drawer/render/tests/workspace/preview.rs)
check the requests and discarded images as visibility changes. The
[Fulcrum tests](../../compositor/tests/suite/workspace_preview.rs) check
the actual pixels, permission and ownership, including [programs reserved
for the person](../../compositor/tests/suite/person_only.rs).

### L48. Keep uncommon OS actions discoverable as the catalog grows

[#1190](https://github.com/crowbaros/crowbaros/issues/1190) · **Needs** [Crowbar bridge](../../lever/README.md#reviews-through-the-crowbar-bridge)

[How harnesses find OS actions](../../lever/README.md#how-harnesses-find-os-actions) · [Large catalog and installed CLI checks](lever-action-discovery-2026-12-15.md)

[Permission checks](lever-action-permissions-2026-12-15.md) · [Ask first checks](lever-action-ask-first-2026-12-15.md) · [Permission files](lever-action-policy-files-2026-12-15.md)

[Resource patterns](lever-action-resource-patterns-2026-12-15.md) · [Where Ask first reads a resource](lever-action-resource-sources-2026-12-15.md)

Before expanding desktop tools, give each action a distinct purpose
and a short description. Use the harness’s discovery support where it
can expose the full permitted catalog reliably. Keep direct tools where
deferral would hide actions. This work can start on the existing bridge
without a graphical guest.

- With a large fixture catalog, find a common and a rarely used action and
  inspect their full schemas. Cover a harness without deferred discovery and
  an unavailable action. Account for the OpenCode catalog truncation that
  direct registration avoids.
- Use the same typed action, permissions, protected ask and record
  regardless of discovery path. Measure what Lever offers separately from
  what the harness exposes. Compare selection and completion in Hone before
  claiming a saving.

### L50. Have the Agent check its visual work by default

[#1519](https://github.com/crowbaros/crowbaros/issues/1519) · **Needs** [L44](#l44-load-only-the-crowbaros-guide-the-work-needs), [Thread workspaces](#os-prerequisites)

An ordinary request for visible work includes a check against the
rendered result. Give each harness a [short completion rule](../../lever/README.md#checking-visible-work)
and keep the details in the [System guide](../../base/desktop/skills/crowbaros/system.md#check-visible-work).

- Compare edits with a reference when available. Correct concrete defects
  within scope, bound retries and inspect the affected detail again.
  Respect Stop, required tests, sharing rules and the person's choices.
- [Script a visible edit](../../lab/void/README.md#check-visible-work) in
  the thread's own window without Viewer actions. Check the fresh pixels
  after correction and the person's focus and pointer throughout. Cover
  unavailable images, an opt-out and nonvisual work. Leave judgments
  about a Model's effectiveness to Hone.

## 7. Room to experiment

Ask for three versions of a change. Try each in its own workspace, combine
two and undo one contribution without losing an edit made in the meantime.

### L31. Warn when delegated edits overlap

[#1078](https://github.com/crowbaros/crowbaros/issues/1078) · **Needs** [L53](#l53-choose-a-target-by-verified-access), [L07](#l07-give-a-read-only-research-task-outside-a-project) · [Q2](lever-plan.md#q1-to-q6-what-a-person-can-delegate), [Q6](lever-plan.md#q1-to-q6-what-a-person-can-delegate), [Q8](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q17](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q55](lever-plan.md#q53-to-q61-copies-integration-and-undo)

Let children edit the parent’s folder within its access. Compare declared work
and observed changes, warn about collisions and offer a way to stop. Report
each file a child changed, also when its brief said to leave the project
alone.

- Run two disjoint edits and then two touching the same file. Show the owners
  and uncertainty before a risky integration. Keep the person’s intervening
  edit.
- Refuse broader access or an unverifiable target. Cover native workers and
  ordinary filesystem activity without silently blocking unrelated writes.

### L32. Start a delegated task in a project copy

[#1079](https://github.com/crowbaros/crowbaros/issues/1079) · **Needs** [L31](#l31-warn-when-delegated-edits-overlap), the choice of folder or copy from [#1334](https://github.com/crowbaros/crowbaros/issues/1334), [Project copies](#os-prerequisites) · [Q8](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q14](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q53](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q54](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q55](lever-plan.md#q53-to-q61-copies-integration-and-undo)

An assignment can ask for [its own copy of the
project](../../lever/README.md#where-a-delegate-works). Lever makes it
before it saves the task. The original project’s restrictions hold in the
copy, or Lever [refuses it](../../lever/README.md#what-refuses-a-copy).
A [guest and the real Codex, Claude Code and OpenCode](lever-delegate-copies-2026-12-26.md)
have run it, and so have [two live councils](lever-council-in-copies-2026-12-26.md).

Bind a managed project copy to a child. Verify the working folder and apply
the original project’s restrictions. Reuse the [project copy facility](lever-project-issues.md#5-concurrent-work)
proposed in [#737](https://github.com/crowbaros/crowbaros/issues/737).
The [projects plan](lever-projects.md) covers independent threads and
project settings.

- Exercise Git and plain folders. Start from current work, including intended
  uncommitted changes, or select a clean revision, branch or earlier point.
  Exclude sensitive and generated content as appropriate.
- Interrupt creation before dispatch. Keep the original intact, never launch
  against the wrong path and retain unique work for recovery.
- Give the child a repair with a required check. Identify the copy and the
  limits of isolation. Keep the check outstanding after the first edit and
  distinguish a passing check in the copy from integration into the original.

### L33. Choose shared work or a copy for each assignment

[#1080](https://github.com/crowbaros/crowbaros/issues/1080) · **Needs** [L32](#l32-start-a-delegated-task-in-a-project-copy) · [Q8](lever-plan.md#q7-to-q13-who-can-take-a-task), [Q17](lever-plan.md#q14-to-q21-what-the-operating-system-contributes), [Q55](lever-plan.md#q53-to-q61-copies-integration-and-undo)

Built with L32 in
[#1079](https://github.com/crowbaros/crowbaros/issues/1079). The parent
chooses with `workspace`. Where nobody chose, Lever [decides by the project
and the named files](../../lever/README.md#where-a-delegate-works). The
person can change it on the card, with `--copy` or by telling the Agent.

Show where the task will work and let the person override the default within
policy. Share the folder for reading and disjoint edits. Separate competing
approaches or likely overlaps.

- Test each default, a person’s override and a conflict discovered during
  admission. Show the actual folder or copy used and record the choice.
- If a required copy is unavailable, refuse the task and leave the original
  alone. Route system experiments only to a supported system copy. Keep a
  child that was limited to reading that way.

### L34. Try competing versions before choosing one

[#1081](https://github.com/crowbaros/crowbaros/issues/1081) · **Needs** [L29](#l29-visit-a-childs-workspace-from-its-row), [L32](#l32-start-a-delegated-task-in-a-project-copy) · [Q56](lever-plan.md#q53-to-q61-copies-integration-and-undo)

[Alternatives](../../lever/README.md#trying-alternatives) start together
in separate writable copies of the same files. If the starting points
disagree or the project has too few places, Lever gives out no briefs.
The drawer and terminal [record a choice](../../lever/README.md#versions)
of one or more versions with the reviewed turns, outcomes, starting points
and working revisions. Applying the choice belongs to L35. The
[scripted desktop route](../../lab/void/README.md#compare-versions)
covers the visits, revision, choice, restart and removal.

- Run three versions from the same starting state. Visit each one and revise
  one without changing the others or the original. Record the selection for
  integration.
- Preserve every unchosen alternative until the person decides. Test a failed
  version, a restart and explicit discard with unique work.

### L35. Integrate selected changes with a recovery point

[#1082](https://github.com/crowbaros/crowbaros/issues/1082) · **Needs** [L32](#l32-start-a-delegated-task-in-a-project-copy) · [Q56](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q57](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q60](lever-plan.md#q53-to-q61-copies-integration-and-undo)

The [shared operation](../../lever/README.md#integrate-copies) compares
managed copies of Git projects and ordinary folders against the files they
started with. [Review delegates in copies](../../lab/void/README.md#review-delegates-in-copies)
exercises selection, cancellation, a separate project check and recovery.

Apply only authorized, reversible, conflict-free changes within the
assignment. Save the state about to change so this integration can be
recovered. Allow automatic integration when these checks pass. For
alternatives, wait for the person to select changes from one or more copies.
The same operation serves copies from threads the person started, with the
[comparison checks in 5b](lever-project-issues.md#5-concurrent-work).

- Combine two selected changes and keep a later edit in the original.
  Interrupt the integration and recover from the saved state without losing
  another edit. Run the relevant checks on the result.
- Resolve routine conflicts within authority. Escalate ambiguous ownership,
  unresolved conflicts and protected actions before applying them. Show known
  irreversible consequences and leave unchosen alternatives untouched.

### L36. Undo just the changes attributable to one task

[#1083](https://github.com/crowbaros/crowbaros/issues/1083) · **Needs** [L35](#l35-integrate-selected-changes-with-a-recovery-point), [Project history](#os-prerequisites) · [Q51](lever-plan.md#q45-to-q52-limits-trust-and-recovery), [Q58](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q59](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q60](lever-plan.md#q53-to-q61-copies-integration-and-undo)

The drawer and terminal use [recovery points](../../lever/README.md#preview-recovery-point-and-restore-recovery-point)
and edit reports to undo one change, turn or task. They keep intervening
edits by the person and other threads. The [checks of ownership and
preview time](lever-selective-undo-2026-12-30.md#attribution-and-preview-time)
cover moved folder links and projects with thousands of reported edits.

- Interleave two tasks with a human edit to the same file. Preview and
  reverse one task and verify the other edits remain, including across
  restart.
- When edits cannot be separated, show the conflict and leave the project
  intact. Identify irreversible external effects that restoring files cannot
  undo.

### L37. Preview and undo a group or thread

[#1084](https://github.com/crowbaros/crowbaros/issues/1084) · **Needs** [L36](#l36-undo-just-the-changes-attributable-to-one-task) · [Q59](lever-plan.md#q53-to-q61-copies-integration-and-undo)

The [same preview](../../lever/README.md#preview-recovery-point-and-restore-recovery-point)
covers groups and threads. It names the changes to put back and the
files to leave in place. The person can review the saved undo and take
it back. [Check the drawer and terminal](../../lab/void/README.md#undo-selected-changes)
or read the [keyboard and desktop results](lever-selective-undo-2026-12-30.md#keyboard-and-desktop)
and the [recovery checks across turns and copies](lever-undo-recovery-2026-12-30.md).

- Preview a group spanning two child tasks. Include a later unrelated edit
  and a recorded external effect. Cancel without changing anything, then
  apply the selected reversal.
- Change a file between preview and confirmation. Invalidate the stale
  preview, show the conflict and cover recovery from an interrupted undo.

### L38. Keep unique work when reclaiming copies

[#1085](https://github.com/crowbaros/crowbaros/issues/1085) · **Needs** [L32](#l32-start-a-delegated-task-in-a-project-copy), [L35](#l35-integrate-selected-changes-with-a-recovery-point) · [Q61](lever-plan.md#q53-to-q61-copies-integration-and-undo)

[Lever Settings](../../lever/README.md#copy-storage) shows disk use across
projects. The person can [review and remove copies](../../lever/README.md#review-copies-remove-copies)
one at a time or by group in the drawer or terminal. The
[cleanup checks in 5b](lever-project-issues.md#5-concurrent-work) also
cover copies the person started through the
[project copy facility](https://github.com/crowbaros/crowbaros/issues/737).

- Keep both a reviewer’s copy and a fully integrated copy until the person
  confirms removal. Ask separately about unique work, including an unpushed
  commit or a file in a plain folder.
- Block removal while a command, pending assignment or returning teammate
  needs the copy. Change a file after review and reject the stale confirmation.
- Interrupt removal and restart. Finish only the approved removal. Verify the
  original is untouched, history remains usable and storage totals reflect
  what is left.

### L39. Try a delegated change in a system copy

[#1086](https://github.com/crowbaros/crowbaros/issues/1086) · **Needs** [L33](#l33-choose-shared-work-or-a-copy-for-each-assignment), [System copies](#os-prerequisites) · [Q55](lever-plan.md#q53-to-q61-copies-integration-and-undo), [Q60](lever-plan.md#q53-to-q61-copies-integration-and-undo)

Use a system copy for a system experiment. Inside the copy the Agent can act
as root without an ask. Wait for the person’s yes to the protected ask
before applying the selection to the real machine.
See [system experiments](../../lever/README.md#system-experiments) for
placement, review and recovery.

- Try a change inside a disposable system copy. Refuse the ask and verify
  the original is unchanged. Repeat with a yes and verify that only the
  changes shown in the ask reach the real machine.
- Handle failure, unavailable isolation and a stale selection without falling
  back to the real system. Identify consequences a copy cannot reverse.

## 8. Working across machines

Send a task to a paired machine. A lost connection must leave a single owner
and a way to find out what happened. When the Agent’s home is shared,
check that [roles](#l19-use-a-saved-role-with-different-models) and
[teams](#l20-assemble-and-reuse-a-team-by-name) travel between paired
machines while their execution history stays local. A single remote
task needs no saved team.

### L40. Give one task to a paired machine

[#1087](https://github.com/crowbaros/crowbaros/issues/1087) · **Needs** [B5](lever-plan.md#one-local-assignment), [C1](lever-plan.md#the-first-council), [Pairing](#os-prerequisites) · [Q20](lever-plan.md#q14-to-q21-what-the-operating-system-contributes)

Resolve the chosen machine, instance, Model, effort and access at the
destination. Keep each thread’s record and enforcement on its own machine.
Offer only work the destination can verify.

- Start one assignment, lose the connection before acknowledgement and
  reconnect. Match the receipt, result and Stop to one remote child. Never
  move a share or root allowance.
- Cover a remote request from a machine without a display, lost pairing and a
  stopped parent. Report uncertainty until the home machine confirms what
  happened.
- Reconnect with a changed destination limit. Preserve the goal and pending
  decision. Report the current limit from the destination before resuming.

### L41. Coordinate one group across paired machines

[#1088](https://github.com/crowbaros/crowbaros/issues/1088) · **Needs** [L40](#l40-give-one-task-to-a-paired-machine), [L13](#l13-stop-one-named-group-without-stopping-its-siblings), [C3](lever-plan.md#the-first-council) · [Q20](lever-plan.md#q14-to-q21-what-the-operating-system-contributes)

Keep a fixed group’s membership and origin while its tasks run on different
paired machines. Apply local policy independently at every destination.

- Finish in reverse order with one remote member offline. Reconnect and
  deliver one attributed result per task and at most one automatic parent
  turn.
- Exercise duplicate delivery, a scoped Stop and a lost pairing. Preserve
  partial results, reject replay and never substitute another machine
  silently.
