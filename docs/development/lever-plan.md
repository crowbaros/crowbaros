# The Lever plan for delegation

Ask the Agent for a second opinion. Keep working, or open a reviewer
beside the parent, ask it a question and come back to one answer. The
same thread should eventually let a person ask for three versions of
a change, try each one on the desktop and keep the parts they like.

**The first local council is on main.** All 16 pieces of the
[first delivery plan](lever-delegation.md#first-pieces) have merged.
The [scripted council](lever-council-2026-12-13.md) and
[live three-provider council](lever-council-isolation-2026-12-14.md#two-live-councils) both
returned a complete group and a group with one reviewer stopped.
The [desktop walkthrough](lever-drawer-2026-12-14.md) followed three
scripted reviewers through a disconnect, a question and a partial return.

[Projects in Lever](lever-projects.md) covers independent threads, Side,
Fork, Branch from here and how to find work in the drawer. The two plans share
[project identity, access checks and copies](lever-project-issues.md#how-this-fits-existing-work).
[Capabilities in Lever](lever-capabilities.md) covers specialized Providers
and harness-backed capabilities, starting with image generation
([delivery checks](lever-capabilities-issues.md)).

[Defaults](#defaults-for-building-lever) · [Where to start](#where-to-start) ·
[Eight goals](#eight-goals) · [Merged work](#merged-work) ·
[65 decisions](#design-decisions) · [Next deliveries](lever-issues.md) ·
[GitHub tracker](https://github.com/crowbaros/crowbaros/issues/1046)

## Defaults for building Lever

Give the Agent the goal, the facts it cannot find for itself and room to
choose how to work. Apply these defaults to new work and to the parts of
Lever we touch. They draw on [Anthropic’s harness guidance](https://claude.dev/blog/unhobbling-agent-harnesses/)
and [OpenAI’s guidance on skills and prompts](https://developers.openai.com/blog/rethinking-skills-and-prompts-for-gpt-6-astra).
CrowbarOS has no baseline from everyday use. The council trials establish
that the parts work together. They cannot tell us which approach works best.

- **Say what done means.** Give the purpose, observable result and any
  real stopping point. Let a plain request suffice. Keep working within
  authority until the goal is met, a decision is needed or work is blocked.
  Ending a turn to wait leaves the goal open. If unattended work stalls,
  leave the specific blocker and what remains in the thread.
- **Explain authority where it matters.** Say which folder or copy is in
  use, what may change and which acts need the person. Lever, the harness
  and the OS enforce access. Preserve explicit choices, project rules,
  protected asks, Stop and read-only limits regardless of prompt wording.
- **Load detail when needed.** Give a skill a short, precise description.
  Point to the relevant guide or script. Put argument rules in the tool
  schema. Prefer a simple tool that serves several uses. Keep typed actions
  for permissions, attribution and recovery. Make omitted evidence reachable.
- **Leave the method open.** Prescribe order only when it matters and say
  why. Use the harness’s effort setting. Avoid emphatic reminders, scripted
  reasoning and routine double checks. Check the finished result against
  the goal. Return a specific failure and bound safe retries. Keep required
  tests and independent checks.
- **Offer help without assigning it in advance.** One thread can finish
  alone. Use a native helper for work that fits there, a Lever child for
  another harness or a separate record. Leave the division of work to the
  Agent within the person’s preferences. Honor an explicit council.
- **Report real constraints.** Show relevant capacity, elapsed time,
  deadlines, remaining limits and whether work can resume when known.
  Distinguish estimates from measurements. Never turn a context window,
  idle timeout or guessed cost into a countdown for finishing the task.

For extra guidance, name the failure it addresses, when it applies and
how to tell when to retire it. Use [Hone](hone-plan.md#how-to-adjust-levers-defaults)
to test changes in the relevant harness and Model. Development can proceed
before Hone has results. Never rewrite the person’s instructions to tune a
default.

## What works today

A harness owns its native subagents. When a parent delegates through
Lever, each delegate gets a fresh child thread with its own session, in the
same folder or in a copy of the project. It has the [parent's access](../../lever/README.md#access-of-a-delegate),
or can only read when Lever can't match the two harnesses or the parent
asked for less. The brief says what the work is. A task names the
turn that asked and the turn that answered. A later message in the
child cannot replace that result. Related assignments form a task group.

Any harness that is ready can take work from a parent with Full access. From
Auto, Claude Code, Codex and Antigravity take work in Auto. A harness
without Auto needs the person's permission in this thread to take work
with Full access. From another mode the parent's own harness gets that
exact mode.

| Harness | Can its main session give work? | What can a delegate limited to reading use? |
| --- | --- | --- |
| Codex | Yes | Offline commands, with [verified limits](lever-codex-review-2026-12-13.md) |
| OpenCode | Yes | Files only, from [2.4.5](lever-opencode-versions-2026-12-23.md), with verified free Models and read-only permissions. [Base bundles 2.4.5](../../base/config.json). |
| Claude Code | Yes, with [proof of each main session call](lever-claude-caller-2026-12-13.md) | [Files only](lever-claude-review-2026-12-13.md) or [offline commands with private scratch space](lever-claude-commands-2026-12-21.md) |
| Antigravity | Yes, from 1.5.30, with [the CLI's own caller IDs](lever-antigravity-delegates-2026-12-23.md) | Files only, from [1.5.30](lever-antigravity-versions-2026-12-23.md), with Gemini Neon at high effort and a verified read-only agent |
| Generic ACP | Requires evidence for the particular server | Nothing yet. Lever refuses the assignment |

The [caller check](../../lever/README.md#reviews-through-the-crowbar-bridge)
distinguishes a main session from its helpers. The
[check of a delegate limited to reading](lever-review-harnesses-2026-12-12.md#what-a-reviewer-can-do)
covers the folder, Model, effort, tools and actual restrictions. A harness
can pass one check without passing the other. The person can also
[give one task from the terminal](../../lever/README.md#delegate).

- **Give work to another thread.** Use a native helper for work that fits
  in the same thread. [`delegate`](../../lever/README.md#delegate) takes one
  to three assignments. Each starts a fresh child, or continues an idle one
  of this parent with a new brief and any text chosen for it. The folder
  needs no project. [Results][L45] inform the remaining work under the
  person's latest instructions. To [retry or replace a choice the person
  made](../../lever/README.md#what-a-report-holds), the parent identifies
  the assignment by its task ID. Each member keeps its own retry and
  access limits, even when two reviewers share a role and Model.
- **[Choose a role or team](../../lever/README.md#named-teams).** Save
  instructions for one assignment or a named set of roles in Lever
  Settings. Ask the Agent to use them, or type `@` in the drawer and
  choose a Model and effort for each role. Use `/team` to review the
  choice or remove it from the draft. Choose **Return** to give an idle
  teammate another assignment from the same parent in the same project.
  Choosing the role again starts a fresh child.
- **Let it do what the parent can.** A delegate can change files, build,
  reach the network and use its harness's own tools within the parent's
  access. It opens and uses windows [in its own workspace][L28] and asks the
  person for its own shares and root approvals. If the parent gets less
  access, so does the delegate.
- **[Visit a child’s workspace][L29].** Choose **Visit** in its row or
  ask the Agent. [Preview the workspace][L30] in the drawer and choose
  the picture to visit. Return to the same place in the parent’s conversation
  or bring one window over. The window and its access stay with the child.
- **[Pass work on][L18].** A delegate can give part of its work to others,
  within the levels and the number at once from Lever Settings. Its task stays
  open until their results are back.
- **[See the access first][L53].** `delegate_targets`, `crowbar-agent targets`
  and the `@` menu show the access each delegate would have, why when it is
  less, and the free places. An assignment can ask for
  [less access](../../lever/README.md#access-of-a-delegate) when the work
  must not be able to change anything, or say that it needs the parent's. It
  is then refused instead of getting less.
- **[Know what changed][L31].** The person and the parent see which files a
  delegate changed, which it shares with another thread and which nobody
  accounts for. A brief that says to leave the project alone is an
  instruction. Lever reports a change and holds nothing back.
- **[Work in a copy][L32].** An assignment can ask for [its own copy of the
  project](../../lever/README.md#where-a-delegate-works), uncommitted work
  included. Lever chooses one when edits are likely to meet, and the person
  can change the choice. The work stays in the copy until the parent or the
  person brings it over. [What was seen](lever-delegate-copies-2026-12-26.md)
  in a guest and on three real harnesses, and [two live
  councils](lever-council-in-copies-2026-12-26.md). A [second scripted
  review](lever-review-copies-2026-12-27.md) kept each child's build output
  and showed both the fix and the whole change.
- **[Compare versions][L34].** Try two or three alternatives in separate
  copies with [the same starting files](../../lever/README.md#trying-alternatives).
  Visit their workspaces, ask one child for another revision and
  [save a choice](../../lever/README.md#versions) in the drawer or terminal.
  Saving a choice leaves the other copies in place. The person can
  [set retention after integration](../../lever/README.md#copy-storage-set-copy-retention)
  or review copies individually.
- **[Discuss an assignment][L17].** A parent can turn on
  [task messages](../../lever/README.md#task-messages) for a group. The
  drawer and terminal show direct messages, group replies and ordinary
  questions. Protected decisions stay in the thread that asked. Without
  messages the delegates work independently.
- **[Say what done means][L47].** A brief is enough. Each assignment can
  also name an observable result and a stopping point. Those
  [conditions](../../lever/README.md#assignment-conditions)
  stay with the assigned turn through a parent move or restart.
  The parent still judges what remains of the person’s request.
- **[Put work in order][L16].** An assignment can [wait for others](../../lever/README.md#starting-after-other-tasks)
  of its request. Lever starts it once they have succeeded, with their results
  and the access that was approved. No Model has to stay at work for that. If
  one of them fails, the work that waited ends unsent and says why. The rest of
  the group goes on. A delegate can put the work it gives on in order too.
- **Run the council.** The [skill](../../base/desktop/skills/council/SKILL.md)
  needs three exact choices and asks for the reviews in the briefs. A
  parent can have at most three active attached children across its
  groups, counting children with running or queued follow-ups.
  [`delegate_targets` shows how many places are free][L46]. A receipt
  means the work was recorded. A child can still fail to start.
- **Get past a passing failure.** When a harness exits before it is ready,
  the system has no room or a provider can't be reached, Lever [starts the
  assignment again][L15] with nothing sent twice. The drawer and terminal
  show the attempt. Stop cancels it.
- **Follow the work.** The [drawer](../../apps/shell/README.md#how-it-behaves-on-the-desktop)
  and [terminal](../../lever/README.md#tasks) show the same assignments.
  A [failed task][L51] gives a safe reason and a next step. Check
  partial work in the child. Leave private output out of the report.
  Stop one child to leave the others working. Stop the parent to stop
  attached work and suppress pending returns.
- **[Make a branch independent][L09].** In the child, choose **Make
  independent…** or run `crowbar-agent promote CHILD`. Confirm to keep
  this branch working when the former parent stops. It keeps the source
  link, the assigned result and the access it has. One that was limited to
  reading stays that way.
- **[Move the parent][L10].** Between turns, choose another Model or
  [change harness](../../lever/README.md#moving-a-parent) while the children
  work. The new session must confirm access in the same folder before
  it gets the assignments, progress, answers and open questions.
- **[Stop a group][L13].** The person or an authorized parent can stop
  unfinished attached assignments and cancel that group's automatic
  return. Completed answers remain readable. Other groups and independent
  threads keep working.
- **Read the answer.** Lever tells a working parent [as each task
  ends](../../lever/README.md#when-results-return) and never reports an answer
  it has read. A waiting parent gets a turn for each result, or one turn with
  the outcomes in request order if it asked for the whole group. Each answer contributes up to
  4,096 bytes of untrusted evidence. The person can open the assigned
  turn for more. The parent can [read the rest][L43] by passing
  `next_task_result` to `task_result`.
  The parent weighs the evidence. A restart holds an unclaimed return
  and never repeats a turn already claimed.
- **[Recover interrupted work][L14].** In the drawer or terminal, the
  person can [resume an unsent assignment](../../lever/README.md#recover-tasks)
  that was limited to reading, or the remaining unsent ones together. A
  prompt that may already have reached the Model needs its own confirmation.
  A delegate with the parent's access is never sent its brief again. The
  person can return saved answers and partial progress without repeating work.
- **[Trace a finding][L12].** In the child, choose **Show evidence** to
  compare the saved observation with the folder and Lever settings.
  Follow the work in either turn. **Draft recheck** lets the person
  ask about the same finding without replacing the original answer.

## Where to start

A parent can [read more of an answer][L43], open a [topic guide][L44],
[continue work when results return][L45] and [check capacity][L46] before
delegating. [Targets][L53] show the access each delegate would have. The
[Lever tracker](https://github.com/crowbaros/crowbaros/issues/1046) gives the order of the work
that follows. Keep ordinary threads and native helpers
usable throughout the next stages. Offer skills, tools and native helpers
wherever their effects fit the assignment and its independence.

1. **Implement and test.** [Coordinated edits][L31] and [copies][L32] work
   today. Preserve intervening work and a recovery point. The parent checks
   the [combined result][L35].
2. **Collaborate.** Let a child [ask the parent][L17] for routine decisions.
   Keep questions for the person and protected asks with their origin.
   Apply [branch limits][L18] and [group Stop][L13].
3. **Keep the request open.** Preserve progress, [resume safely][L14],
   [bound retries][L15] and keep interactive work responsive under
   [project limits][L26]. The parent may wait for an event or work on,
   then accept the evidence, request corrections or reassign within policy.

Each delivery includes its [experience and evidence](lever-issues.md#experience-and-evidence).
The person sees the work inline, can inspect or intervene in the child
and returns to the same draft. Keep setup and successful recovery quiet.
Report the cause, attempted recovery and remaining work when blocked.

### Carry the defaults into later work

| When building | What to carry forward |
| --- | --- |
| Coordination · [L47], [L14]–[L18] | Preserve the goal and stopping conditions through handoff and recovery. Let the parent choose dependencies and messages. Avoid automatic chains of specialists. |
| Agent’s home · [L19]–[L22] | Resolve guidance globally and by machine, harness and project. Keep teams optional. Show where applicable guidance came from and distinguish availability from observed use. |
| Activity · [L23]–[L27], [L42] | Explain queues and actual budgets. Preserve current work through compaction. Count the cost of summaries prepared but never used. |
| Desktop · [L28]–[L30] | Keep new actions [discoverable through the bridge][L48]. Explain window ownership, active shares and the person’s priority. |
| Copies · [L31]–[L39] | Identify what is disposable, what touches the original and where approval is needed. Check the integrated result before declaring success. |
| Paired machines · [L40]–[L41] | Recheck authority and limits at the destination. Preserve the goal across a disconnect and show when completion is unknown. |

## Eight goals

The goals describe what a person gains. They span several
[CrowbarOS milestones](../VISION.md#what-we-build-first). Use the
[prerequisites](lever-issues.md#os-prerequisites) and GitHub blockers
to choose work. A later goal can have a piece ready before an earlier
goal is complete.

| Goal | Progress | Decisions |
| --- | --- | --- |
| [1. Threads working together](lever-issues.md#1-threads-working-together) | L01–L10 are complete. A parent can reuse a child or move while children work. The [system skill][L44] links to separate guides. [Results][L45] return to the work that asked for them. | Q1–13, Q19, Q21–22, Q26, Q28 |
| [2. Seeing the work](lever-issues.md#2-seeing-the-work) | [Follow and answer a child](lever-drawer-2026-12-14.md) beside its parent, [inspect the evidence](../../lever/README.md#task-evidence) and request a fresh check. The parent can [read the full assigned answer][L43]. | Q4–5, Q18–19, Q38–44, Q50–51, Q60 |
| [3. Coordinating work](lever-issues.md#3-coordinating-work) | A parent hears of [each result](../../lever/README.md#when-results-return) or of the whole group. [Assignment conditions][L47] survive a move and restart. A group can [exchange messages][L17]. The person or parent can [stop a group][L13]. The person can [recover interrupted work][L14]. A delegate can [give part of its work to others][L18]. A task can [start after others][L16]. | Q9, Q13, Q16, Q22–29, Q47–51 |
| [4. Teams and roles](lever-issues.md#4-teams-and-roles) | [Saved roles and teams](../../lever/README.md#named-teams) work with ordinary assignments. A parent can resume an idle teammate in the same project. The council still takes explicit choices. [L19 through L22 checks](lever-roles-teams-2026-12-30.md) | Q29–36 |
| [5. Managing activity](lever-issues.md#5-managing-activity) | The mark opens [Activity][L24] across the machine. A parent can [check capacity][L46] before delegating. Parents share [project places][L25] and [resource limits][L26]. The person can [stop a group][L27] and keep its finished answers. | Q37, Q41, Q45–46, Q52 |
| [6. Working alongside the Agent](lever-issues.md#6-working-alongside-the-agent) | Ordinary threads can use windows and get a [completion rule for visible work][L50]. [L48] is complete with [checks of action discovery in a large catalog](lever-action-discovery-2026-12-15.md). A delegate has its own workspace. [Preview it in its row][L30], visit it or ask the Agent to take you there. | Q14–15, Q19, Q40–41 |
| [7. Room to experiment](lever-issues.md#7-room-to-experiment) | Delegates can read and edit the parent’s folder with [warnings about overlaps][L31], work in [their own copies][L32] and [try alternatives][L34]. The person can [compare, apply and recover selected changes][L35]. They can [undo one change, turn or task][L36] or [review and undo a group or thread][L37]. | Q6, Q8, Q17, Q50, Q53–61 |
| [8. Working across machines](lever-issues.md#8-working-across-machines) | A person can assign a group across paired machines or offer a destination to the Agent for a reviewed read-only handoff. | Q20, Q32 |

## Merged work

The [first delivery plan](lever-delegation.md) gives each piece its
original prerequisites and acceptance checks. The links below pair
each issue with the pull request that delivered it. Several pieces
took two changes. The [architecture review](../research/lever-delegation.md)
and [design](https://github.com/crowbaros/crowbaros/pull/847) came first.

### Foundation

| Piece | Outcome | Issue → pull request |
| --- | --- | --- |
| A1 | Distinguish who starts a turn. Only an accepted message from the person lifts Stop. | [#848](https://github.com/crowbaros/crowbaros/issues/848) → [#849](https://github.com/crowbaros/crowbaros/pull/849) |
| A2 | Prepare, record and launch a turn separately. A failed write starts nothing. | [#850](https://github.com/crowbaros/crowbaros/issues/850) → [#851](https://github.com/crowbaros/crowbaros/pull/851) |
| A3 | Check each harness and distinguish a Codex subagent’s calls from the parent’s. | [#852](https://github.com/crowbaros/crowbaros/issues/852) → [#946](https://github.com/crowbaros/crowbaros/pull/946), [#945](https://github.com/crowbaros/crowbaros/issues/945) → [#954](https://github.com/crowbaros/crowbaros/pull/954) |
| A4 | Save a wait and the turn it starts together. | [#953](https://github.com/crowbaros/crowbaros/issues/953) → [#956](https://github.com/crowbaros/crowbaros/pull/956) |

### One local assignment

| Piece | Outcome | Issue → pull request |
| --- | --- | --- |
| B1 | Show which reviewers a thread can use and why others are unavailable. | [#957](https://github.com/crowbaros/crowbaros/issues/957) → [#967](https://github.com/crowbaros/crowbaros/pull/967) |
| B2 | Set delegation preferences, eligible instances and folder limits. | [#970](https://github.com/crowbaros/crowbaros/issues/970) → [#980](https://github.com/crowbaros/crowbaros/pull/980), [#979](https://github.com/crowbaros/crowbaros/issues/979) → [#993](https://github.com/crowbaros/crowbaros/pull/993) |
| B3 | Keep the assignment linked to both turns. | [#966](https://github.com/crowbaros/crowbaros/issues/966) → [#969](https://github.com/crowbaros/crowbaros/pull/969) |
| B4 | Show the same parent and child in the drawer and terminal. | [#994](https://github.com/crowbaros/crowbaros/issues/994) → [#1008](https://github.com/crowbaros/crowbaros/pull/1008) |
| B5 | Keep the assigned result through follow-ups and restart. Stop attached work from an idle parent. | [#999](https://github.com/crowbaros/crowbaros/issues/999) → [#1016](https://github.com/crowbaros/crowbaros/pull/1016), [#1006](https://github.com/crowbaros/crowbaros/issues/1006) → [#1021](https://github.com/crowbaros/crowbaros/pull/1021) |
| B6 | Request one verified read-only review from the terminal. | [#1019](https://github.com/crowbaros/crowbaros/issues/1019) → [#1027](https://github.com/crowbaros/crowbaros/pull/1027) |

### The first council

| Piece | Outcome | Issue → pull request |
| --- | --- | --- |
| C1 | Bring the result back once when the parent is free. | [#1023](https://github.com/crowbaros/crowbaros/issues/1023) → [#1029](https://github.com/crowbaros/crowbaros/pull/1029) |
| C2 | Let a verified main session delegate, inspect a result or cancel a task. | [#1025](https://github.com/crowbaros/crowbaros/issues/1025) → [#1032](https://github.com/crowbaros/crowbaros/pull/1032) |
| C3 | Run an ordered group in parallel. Keep partial outcomes and return one report. | [#1030](https://github.com/crowbaros/crowbaros/issues/1030) → [#1034](https://github.com/crowbaros/crowbaros/pull/1034) |
| C4 | Follow live progress and requests on the turn that asked. | [#1033](https://github.com/crowbaros/crowbaros/issues/1033) → [#1036](https://github.com/crowbaros/crowbaros/pull/1036) |
| C5 | Work beside a child and return to the same place. | [#1035](https://github.com/crowbaros/crowbaros/issues/1035) → [#1039](https://github.com/crowbaros/crowbaros/pull/1039) |
| C6 | Run the council skill with three chosen reviewers and bring their answers together. | [#1038](https://github.com/crowbaros/crowbaros/issues/1038) → [#1041](https://github.com/crowbaros/crowbaros/pull/1041) |

## Design decisions

The [vision](../VISION.md#when-threads-work-together) defines the
experience. The [architecture guide](../architecture.md#delegation-between-threads)
defines ownership and enforcement. Use the [glossary](../../GLOSSARY.md#the-agent)
for thread, task, task group, role and team. The [shared account](../architecture.md#what-is-not-separated)
limits what Lever can guarantee about access to files.

Each Q number identifies one decision. **In use** applies to what works
today. **Partial** identifies the part still missing. **Planned**
describes future behavior. **Rule** guides every delivery. Follow A, B
and C references to merged work and L references to acceptance checks.
Keep these numbers stable when updating status.

### Q1 to Q6. What a person can delegate

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q1** | Keep native subagents in their owning thread. Give delegated children their own sessions and records. Show both in the drawer with the controls each supports. | **In use** · The drawer can show a delegate beside a native helper. [B4] [C4] |
| **Q2** | A task can be research, writing, troubleshooting or desktop work. It needs no project or Git repository. | **In use** · There is one [delegate](../../lever/README.md#delegate), and its brief says what the work is. It runs in a plain folder too. [B6] [L07] [L28] [L31] |
| **Q3** | Let the person choose **Only when I ask**, **Ask before delegating** or **Whenever useful**. Default to **Whenever useful**. | **In use** · [Lever Settings](../../apps/lever-settings/README.md#pages-and-live-sync) controls the preference. Harness checks still apply. The bridge asks the person when a stricter preference requires it. [B2] [C2] |
| **Q4** | Keep attached work under its parent. Let the person make a child independent without losing its history. | **In use** · The drawer and terminal confirm promotion. The [branch checks](lever-promotion-2026-12-15.md) cover Stop, restart and the original result. [C4] [L09] |
| **Q5** | Show purpose, elapsed time, progress and requests on the turn that asked. Choose **Waiting for you** above the parent conversation to open the child that asked. | **In use** · The child has its own composer and Stop. Open it to inspect, answer or steer. The [desktop walkthrough](lever-drawer-2026-12-14.md) exercises the shortcut from both layouts. [C4] [C5] [L11] |
| **Q6** | Let a capable harness use its native workers for concurrent edits within its permissions. Let a separate Lever child edit within its parent’s access. | **In use** · The drawer can show [Swarm workers](antigravity-worker-rows-2026-12-12.md). A Lever child can edit when its parent can, unless it was [given less access](../../lever/README.md#access-of-a-delegate). [B6] [L31] |

### Q7 to Q13. Who can take a task

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q7** | Prefer a harness’s own helpers when they fit the task. Use Lever when work needs another harness or its own thread. | **Partial** · The [delegation guide](../../base/desktop/skills/crowbaros/delegation.md) guides the choice. An independent opinion comes from a fresh thread. [C2] [L07] |
| **Q8** | Offer shared work in the parent’s folder and work in separate writable copies. Respect the person’s choice within policy. | **In use** · A child works in the parent’s folder or in [its own copy](../../lever/README.md#where-a-delegate-works), as the parent asks. The person can change that on the card, with `--copy` or by telling the Agent, and can [start a thread in a separate copy](../../apps/shell/README.md#where-a-draft-works). Q55 covers how to choose a place to edit. [L31] [L32] [L33] |
| **Q9** | Allow nesting for eligible work. Start with configurable limits of three levels and eight active delegated threads per originating thread. Native helpers stay with their harness. | **In use** · A parent can have three active attached delegates across all groups. [Lever Settings](../../apps/lever-settings/README.md#pages-and-live-sync) hold the levels and the number at once. A task that waits for others counts from the request on. A delegate that can only read can give work on Codex and OpenCode. [C3] [L18] |
| **Q10** | Allow automatic selection among eligible instances and Models. Default **Allow delegation** on for enabled instances. Honor an explicit instance, Model and effort. | **Partial** · Discovery respects the settings. A council asks for missing choices. More adapters need separate proof for giving work and for a delegate limited to reading. [B1] [B2] [L01] [L02] [L03] [L04] [L05] |
| **Q11** | Start fresh with the brief, applicable instructions, skills and project context. Choose what to share for each assignment. Start fresh for an independent opinion. | **Partial** · An assignment takes a brief with optional conditions and selected text. Enabling [task messages](../../lever/README.md#task-messages) never copies the parent’s conversation. A returning child keeps its own conversation. Shares stay with their owner. [B6] [L07] [L17] [L47] |
| **Q12** | Inherit applicable standing limits and let the parent narrow them. Never inherit a share or root allowance. Withhold work unless the actual limits can be verified. | **Partial** · A child gets the parent’s access, or read-only where Lever can’t match the two or the parent asked for less. The person and the parent see which before the brief is sent. The child loses access when the parent does. Confirm the instance and folder again on launch and follow-up. [A3] [B6] [L01] [L02] [L03] |
| **Q13** | Let a parent continue and receive individual results as they arrive, or wait for selected work. Show which it chose. Lever wakes the parent without polling. | **In use** · A working parent gets [a notice as each task ends](../../lever/README.md#when-results-return). A waiting one is woken by each result, or once for the whole group if it asked for that. Both clients show the choice and a parent waiting for results. The council asks for one ordered report. The person’s messages go first. Work that needs a chosen set of tasks [starts after them](../../lever/README.md#starting-after-other-tasks). [C1] [C2] [C3] [L07] [L16] |

### Q14 to Q21. What the operating system contributes

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q14** | Give a child the processes, windows, workspace, input, waits and copies an ordinary thread can use within the assignment’s permissions. | **In use** · A delegate has its own workspace, windows, input and waits, as any thread with its access does, and can have its own copy of the project. [B6] [L28] [L32] |
| **Q15** | Ask Fulcrum for a live preview only while visible. Visit the workspace, step in or bring a window over. The person’s input takes priority. | **In use** · [Preview, visit, return and Bring here](../../lab/void/README.md#visit-a-childs-workspace) check live ownership. Only visible, permitted previews request frames. [L29] [L30] |
| **Q16** | Let collaborators send direct messages across harnesses and share a discussion visible to the parent and the person. | **In use** · The bridge supports direct and group messages in any group that asks for them. The [scripted check](../../lab/void/README.md#review-task-messages) covers both clients and the return to the parent. [L17] |
| **Q17** | Use declared work and observed file activity to warn about overlapping edits. Explain uncertainty and offer a separate copy. | **In use** · Lever [names shared files and says when nobody accounts for a change](../../lever/README.md#overlapping-edits). It leaves ordinary filesystem operations alone and promises no isolation in a shared folder. A new draft [names who works in its folder and offers a separate copy](../../apps/shell/README.md#where-a-draft-works). An assignment whose named files are likely to meet other work [gets one](../../lever/README.md#where-a-delegate-works) unless somebody chose. [L31] [L33] |
| **Q18** | A result links to findings, decisions, files, tests, captures, open questions and recommendations where available. The parent weighs the evidence. | **In use** · A finding links to the assigned turn and the parent’s work. Inspect recorded edits, test commands and permitted captures alongside the revision when available. The bridge [checks each answer page](lever-result-pages-2026-12-15.md) against the assignment. [B3] [C1] [L12] [L43] |
| **Q19** | Let the person redirect or stop work at any level, visit it or make an attached branch independent. Keep emergency Stop available. | **Partial** · Child, group, parent and global Stop follow the new ownership after promotion, at every level. Visit the attached child from its row and return to the same place. [B5] [C5] [L09] [L13] [L18] [L29] |
| **Q20** | Keep the record and policy on each thread’s own machine. Hand work across paired machines and let the person answer remote requests. | **Available** · [Read-only assignments and handoffs](../../lever/fleet-tasks.md) preserve the owner, scope, Stop and result across reconnect. [L40] [L41] |
| **Q21** | Rework the parts of Lever that block a safe assignment. Preserve ordinary thread and harness behavior. The drawer, terminal and bridge share Lever operations. | **In use** · Turn preparation, the durable write and launch are separate. The caller’s authority is distinct from the message origin. [A1] [A2] [A4] [C2] |

### Q22 to Q29. Tasks, groups and ownership

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q22** | A task ends while its thread can live on. Let the parent use an idle child again or choose a fresh one. | **In use** · A parent can continue an idle child, which keeps its access. Each assignment keeps its own answer through follow-ups and restart. Start fresh for an independent opinion. [B3] [C5] [L08] |
| **Q23** | Group related tasks by purpose, with progress, results, communication and Stop. A single assignment needs no team setup. | **In use** · Groups have labels, ordered results and Stop. A group can opt into discussion. [C3] [C4] [L13] [L17] |
| **Q24** | Default to independent work. Let collaborators communicate, or run tasks in sequence as prerequisites finish. Enforce the chosen mode on reads and messages. | **In use** · Delegates work independently unless their group exchanges messages. Discussion requires the current assignment. A group can instead [put its tasks in order](../../lever/README.md#starting-after-other-tasks). [C3] [L16] [L17] |
| **Q25** | Let Lever start a task once its prerequisites succeed without keeping a Model running to coordinate it. | **In use** · An order can only point back, so it has no cycle. The drawer and terminal say what a task waits for or why it [never started](../../lever/README.md#starting-after-other-tasks). Lever checks the access, folder and limits again before the start. [L16] |
| **Q26** | Stop a task and its descendants, a group and its members, or a thread and its attached branch. Promotion ends the former parent’s control. Super+Escape reaches all work. | **In use** · Stop on a task or a group also reaches the work given under it. Group Stop spares sibling groups, promoted branches and recorded results. [B5] [C1] [L09] [L13] [L18] |
| **Q27** | Preserve relationships, pending work, dependencies and outcomes across restart. Offer individual or collective recovery without blindly repeating an effect. | **In use** · For work limited to reading, a person can resume one unsent assignment or the remainder and confirm an uncertain prompt individually. Any group can return its saved progress once. A task that waits for others keeps its order and approval and still starts after a restart. Its result stays on hold with the rest. [B5] [C1] [L14] [L16] |
| **Q28** | Change a parent’s harness or Model while compatible children continue. Hand over assignments, progress, available results and pending decisions. | **In use** · The [handoff check](lever-parent-handoff-2026-12-15.md) follows the same children across a verified move, cancellation, Stop and restart. The parent keeps ownership and can read the [conditions for each assignment](lever-assignment-goals-2026-12-15.md). [B6] [L10] [L47] |
| **Q29** | Keep a teammate’s role and project thread when its process shuts down. Resume that member on demand. | **In use** · The same parent can resume an idle teammate after a restart. Each task keeps its own answer and link to the assigned turn. [L08] [L21] |

### Q30 to Q37. Teams, roles and the composer

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q30** | Save named teams and assemble others for one job. Invoke them in language, a skill or the drawer. | **In use** · Name the team in `delegate` or choose it with `@`. A single role or a group of assignments needs no saved team. The council skill takes its own explicit choices. [C6] [L20] [L22] |
| **Q31** | Define a role by its instructions. Choose the harness and Model separately. | **In use** · The same role can go to two eligible Models. The task identifies the selected and shadowed definitions, and distinguishes delivery from actual use. [L19] |
| **Q32** | Keep readable, versioned roles and teams in the Agent’s home. Edit them in Lever Settings and share definitions across paired machines. | **Partial** · Lever Settings edits and restores definitions by scope. The Agent’s home keeps their Git history. Task results stay in local threads. [Reviewed definitions](../../lever/linked-projects.md#carry-reviewed-definitions) can be applied to a linked project. The link does not transfer files. [L19] [L20] |
| **Q33** | Keep a teammate’s knowledge in its project threads. Let the person start fresh even in a familiar project. | **In use** · Choose **Return** to continue a teammate explicitly. Choosing a role or team starts fresh, even in the same project. A different parent or Model requires a fresh thread. [L21] |
| **Q34** | Use `@` to pick files, harnesses, Models, roles or teams, `$` for skills and `/team` to manage the team. Show distinct, removable choices in the message box. | **In use** · The [drawer](../../apps/shell/README.md#how-it-behaves-on-the-desktop) distinguishes a role, a team and a returning teammate from a file, individual delegate or skill. `/team` changes the current message’s choice. [L49] [L22] |
| **Q35** | Let skills use Lever’s MCP bridge for team discovery, assignments, messages and results. | **In use** · `delegate_targets` lists applicable roles, teams and idle teammates. `delegate` checks the entire team before starting. Message, result and Stop tools work with the assigned tasks. [C2] [C6] [L17] [L20] |
| **Q36** | Offer researcher, implementer, reviewer and tester roles and small example teams. Avoid requiring a particular subscription. | **In use** · The four example roles and [second-look](../../lever/README.md#named-teams) leave the harness and Model open. The example team can use a single harness. [L19] [L20] |
| **Q37** | Reach an optional machine-wide Activity view from the mark. Show what is working, waiting, finished and using resources. | **In use** · Shift-click the mark or press Ctrl+Shift+A in the drawer to inspect [Activity](../../lever/README.md#inspect-activity), visit the owning thread and review what Stop will affect. [L23] [L24] [L26] |

### Q38 to Q44. Progressive disclosure

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q38** | Lead with the purpose and a harness icon. Let a person inspect Model, effort and permissions in the details. | **In use** · Expanding a task group reveals the harness icon, Model, effort and the child’s access. Open the evidence for the observed access and outcome. [C4] [L11] [L12] |
| **Q39** | Show progress as work happens. Fold completed work unless the person expanded it or something still needs attention. | **In use** · Questions, failures and interrupted work stay visible. A stopped group can be folded by hand. [C4] |
| **Q40** | Use Back when narrow, parent and child side by side when wide, and add the thread list when space permits. Keep focus, drafts and reading position. | **In use** · The shell remembers reading position and composer focus for the last 16 threads. The [desktop walkthrough](lever-drawer-2026-12-14.md) covers navigation, drafts, earlier turns and reconnect. [C5] [L11] |
| **Q41** | Use the mark to communicate progress without opening the drawer. Offer a brief summary on hover or by keyboard and go straight to the chosen request. | **Built** · Hover over Waiting or Working, or search for Agent Activity in the launcher. Choose a request by project, thread and turn. Back restores the draft. [C4] [L23] |
| **Q42** | Keep one answer in the parent. Identify agreement, dissent, missing evidence, decisions and next steps. Keep each source accessible. | **In use** · The council skill asks for citations to the assigned turns. The [live council](lever-council-isolation-2026-12-14.md#two-live-councils) cited three turns and identified a stopped reviewer in a second trial. The council asks for scores only on request. [C1] [C6] [L06] [L45] |
| **Q43** | Offer meaningful drawer operations through ordinary language, with the same permissions and protected asks. | **Partial** · The bridge supports giving work to individuals and teams, reading results, group Stop and [visiting a child’s workspace](../../lever/README.md#the-agents-task-tools). Apply the same checks to each new control. [C2] [L13] [L20] [L29] |
| **Q44** | Use progressive disclosure throughout. Start with a conversation. Keep the details and control close to the task, with no separate advanced mode or required setup. | **Rule** · Test first use and explicit choices. Apply the same principle to skills and tools the Agent can discover. [C4] [C5] [L11] [L22] [L44] [L48] |

### Q45 to Q52. Limits, trust and recovery

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q45** | Set defaults in Lever Settings for concurrency, CPU and memory with project overrides. Explain queued work. Show reported token use and cost separately from estimates. | **In use** · Lever Settings sets defaults and project overrides for concurrent delegates, CPU and memory. The [project queue](../../lever/README.md#waiting-for-a-project-place) explains waits. Activity shows enforcement, reported usage and estimates. The Agent can [check its own limits](../../lever/README.md#time-and-limits). [C3] [L46] [L25] [L26] |
| **Q46** | Apply project and instance restrictions to automatic delegation, skills and team choices. The most restrictive applicable rule wins. | **In use** · Lever checks every assignment against the folder, instance and enclosing limits. A saved role can require an ability and cannot grant one. A team with an ineligible member cannot start. [B2] [B6] [L20] |
| **Q47** | Keep the origin of a relayed request. No other thread can grant it access, answer a protected ask or transfer a share. | **Partial** · Each relay keeps its original thread and turn. Only ordinary questions can receive a parent answer. A request stays in the thread that asked, at any level. [B6] [C2] [L17] [L18] [L04] [L05] |
| **Q48** | Bound retries with backoff for safe transient failures. Respect denial. Report usage limits, preserve explicit choices and let the parent replace an automatic choice within the same limits, preserve crash progress and hold failed dependents. | **In use** · Lever [starts an assignment again](../../lever/README.md#starting-an-assignment-again) up to three times when its prompt never left Lever. A held group can report partial progress and flag uncertain effects for a decision. Independent tasks can finish after a refusal or a usage limit. A target the person chose stays theirs to replace. Work that waits for a failed task ends unsent and says which one failed. [C3] [L14] [L15] [L16] |
| **Q49** | Reject dependency cycles, bound repeated delegation and automatic replies, and show the parent what is stuck. | **In use** · A message or reply limit closes discussion with a warning. Stop breaks a pending wait. An order of tasks can’t have a cycle, and a waiting task names what holds it. A thread can’t give work to itself or to one above it, and the levels and the number at once are limited. [L16] [L17] [L18] |
| **Q50** | Identify the revision or snapshot examined. Flag possibly stale evidence and allow a focused recheck, including observable files or settings outside Git. | **In use** · Lever labels the child’s answer separately from its own comparison of the revision, folder metadata and Lever settings. A recheck gets its own turn. [C6] [L12] |
| **Q51** | Keep a local history of assignments, actual targets, instructions, messages, requests, outcomes and changes. Respect deletion and retention. Exclude credentials and private Model reasoning. | **Partial** · The assigned turn keeps its observation. The group keeps attributed messages. Deletion removes dependent records. The file history pairs edit reports with recovery points. Concurrent edits to the same lines can remain inseparable. [B3] [C1] [L12] [L17] [L36] |
| **Q52** | A harness can keep working once it has a prompt. Offer Stop for the group and let the person give new work later. | **In use** · [Stop group](../../lever/README.md#stop-group) ends attached work and cancels its pending report. [Recovery][L14] leaves uncertain sends for the person to decide. [L27] |

### Q53 to Q61. Copies, integration and undo

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q53** | Support copies of Git projects and ordinary folders. Use worktrees or filesystem copies, including copy-on-write where available. Hide the mechanics. | **In use** · The [person's copy operations](../../lever/README.md#create-project-copy-project-copies-cancel-project-copy) prepare and list both kinds, and a new thread, a fork or a terminal launch can [work in one](../../lever/README.md#launch-thread). An assignment can [have one of its own](../../lever/README.md#where-a-delegate-works), from a Git project or an ordinary folder. [L32] |
| **Q54** | Start a copy from current work, including intended uncommitted edits. Allow a clean revision, branch or earlier point. Respect exclusions for sensitive and generated content. | **In use** · Lever [preserves staged and unstaged changes and reports exclusions](lever-project-copies-recheck-2026-12-16.md). The person sees them before the first message. A delegate’s copy starts the same ways. Its receipt names what was left out, and the child is told. For earlier work both can start from the files saved at a [recovery point](../../lever/README.md#create-project-copy-project-copies-cancel-project-copy) in that folder. [L32] |
| **Q55** | Share the folder for reading and unrelated edits. Separate likely overlaps and competing implementations. Try system changes in a system copy. | **In use** · The drawer and terminal show the choice for a thread the person starts and for each assignment. The parent chooses, the person can change it, and [Lever chooses a copy](../../lever/README.md#where-a-delegate-works) for a likely overlap. A copy that cannot be made sends nothing and never falls back to the original. A [system experiment](../../lever/README.md#system-experiments) runs in the child's own disposable system copy. [L31] [L32] [L33] [L39] |
| **Q56** | Try alternatives in separate workspaces. Keep one, combine selected changes, ask for another iteration or discard all. | **Partial** · The person can compare, revise, choose one or several versions and discard copies explicitly. The choice names the reviewed turns and working files. The drawer and terminal [combine selected changes](../../lever/README.md#integrate-copies) from up to three copies as a separate step. [L34] [L35] |
| **Q57** | Let the parent resolve routine conflicts within its authority. Integrate only reversible, verified work with a recovery point and no unresolved conflicts. | **In use** · A parent in Auto or Full access can bring back assigned, reported edits with matching file evidence. Lever holds ambiguous work and alternatives for the person. A [saved result](../../lever/README.md#integrate-copies) separates application from the project check. [L35] |
| **Q58** | Reverse only the work attributable to the selection. Preserve intervening edits by the person and other threads. | **In use** · Lever checks saved edits against the current file and keeps later lines. A file with inseparable changes stays in place. [L36] |
| **Q59** | Preview undo for an individual change, turn, task, group or thread. Show what goes, what stays and what cannot be reversed. | **In use** · The drawer and terminal share one preview. Confirmation rechecks it and keeps a receipt for taking back even a partial undo. [L36] [L37] |
| **Q60** | Identify known irreversible effects before acting. Wait for the person’s yes where required. Keep those limits visible in history and recovery. | **Partial** · Confirmations, briefs and follow-ups explain that messages sent to a Model cannot be recalled. Copy review and recovery explain which files change and which command effects remain. A delegated system change needs a personal yes for the selected files and keeps the helper’s recovery record. Undo shows recorded tool activity and warns that messages and external effects stay. [L12] [L35] [L36] [L39] |
| **Q61** | Reclaim disposable copies only after safe integration or explicit discard. Keep unique work. Show storage, retention and cleanup choices in Lever Settings. | **In use** · [Lever Settings](../../lever/README.md#copy-storage-set-copy-retention) measures storage and lets the person choose how long to keep fully integrated copies. Lever keeps uncertain work and [asks separately](../../lever/README.md#review-copies-remove-copies) before discarding unique work. [L38] |

### Q62 to Q65. How to deliver the work

| Decision | What the person can expect | Status and evidence |
| --- | --- | --- |
| **Q62** | Review ownership, storage, events, permissions, harnesses, lifecycle and testability before deciding what to replace. | **Rule** · The [source review](../research/lever-delegation.md) records the alternatives and failure cases. [A1] [A2] [A3] [A4] |
| **Q63** | Keep the vision, architecture, glossary, delivery dependencies and proofs in Git. Define the acceptance case before filing each implementation issue. | **Rule** · A reader can start at an issue, find its prerequisites and tell what evidence would close it. [#1047](https://github.com/crowbaros/crowbaros/issues/1047) |
| **Q64** | Deliver one coherent outcome per pull request. Keep CrowbarOS, ordinary threads and native helpers usable at each step. | **Rule** · Follow the [repository checks](../../AGENTS.md#checks) and update the relevant contract with the change. [#1047](https://github.com/crowbaros/crowbaros/issues/1047) |
| **Q65** | Constrain the first implementation to one local assignment and an independent council. Keep the rest of the design available for subsequent work. | **Rule** · All 16 initial pieces are merged. Three live providers returned one report. The [graphical walkthrough](lever-drawer-2026-12-14.md) used scripted reviewers. [C6] [L06] [L11] |

[A1]: #foundation
[A2]: #foundation
[A3]: #foundation
[A4]: #foundation
[B1]: #one-local-assignment
[B2]: #one-local-assignment
[B3]: #one-local-assignment
[B4]: #one-local-assignment
[B5]: #one-local-assignment
[B6]: #one-local-assignment
[C1]: #the-first-council
[C2]: #the-first-council
[C3]: #the-first-council
[C4]: #the-first-council
[C5]: #the-first-council
[C6]: #the-first-council
[L01]: lever-issues.md#l01-qualify-claude-code-for-read-only-reviews
[L02]: lever-issues.md#l02-qualify-antigravity-for-read-only-reviews
[L03]: lever-issues.md#l03-qualify-opencode-for-read-only-reviews
[L04]: lever-issues.md#l04-identify-the-claude-code-session-requesting-work
[L05]: lever-issues.md#l05-identify-the-antigravity-session-requesting-work
[L06]: lever-issues.md#l06-demonstrate-a-live-council-with-three-providers
[L07]: lever-issues.md#l07-give-a-read-only-research-task-outside-a-project
[L08]: lever-issues.md#l08-give-an-idle-child-another-assignment
[L09]: lever-issues.md#l09-make-an-attached-branch-independent
[L10]: lever-issues.md#l10-move-a-parent-while-its-children-keep-working
[L11]: lever-issues.md#l11-check-the-review-drawer-on-a-running-desktop
[L12]: lever-issues.md#l12-trace-findings-to-the-work-a-reviewer-saw
[L13]: lever-issues.md#l13-stop-one-named-group-without-stopping-its-siblings
[L14]: lever-issues.md#l14-resume-interrupted-assignments-deliberately
[L15]: lever-issues.md#l15-retry-only-failures-known-to-be-safe
[L16]: lever-issues.md#l16-start-a-task-when-its-prerequisites-finish
[L17]: lever-issues.md#l17-let-collaborating-threads-exchange-visible-messages
[L18]: lever-issues.md#l18-delegate-within-a-bounded-branch
[L19]: lever-issues.md#l19-use-a-saved-role-with-different-models
[L20]: lever-issues.md#l20-assemble-and-reuse-a-team-by-name
[L21]: lever-issues.md#l21-return-to-a-teammate-within-one-project
[L22]: lever-issues.md#l22-choose-a-file-teammate-or-skill-in-the-composer
[L23]: lever-issues.md#l23-go-from-the-agents-mark-to-a-waiting-child
[L24]: lever-issues.md#l24-inspect-activity-across-the-machine
[L25]: lever-issues.md#l25-queue-assignments-that-exceed-a-project-budget
[L26]: lever-issues.md#l26-show-and-limit-resource-use-by-project
[L27]: lever-issues.md#l27-keep-stop-available-for-attached-work
[L28]: lever-issues.md#l28-give-a-delegated-desktop-task-its-own-workspace
[L29]: lever-issues.md#l29-visit-a-childs-workspace-from-its-row
[L30]: lever-issues.md#l30-preview-a-childs-workspace-only-while-visible
[L31]: lever-issues.md#l31-warn-when-delegated-edits-overlap
[L32]: lever-issues.md#l32-start-a-delegated-task-in-a-project-copy
[L33]: lever-issues.md#l33-choose-shared-work-or-a-copy-for-each-assignment
[L34]: lever-issues.md#l34-try-competing-versions-before-choosing-one
[L35]: lever-issues.md#l35-integrate-selected-changes-with-a-recovery-point
[L36]: lever-issues.md#l36-undo-just-the-changes-attributable-to-one-task
[L37]: lever-issues.md#l37-preview-and-undo-a-group-or-thread
[L38]: lever-issues.md#l38-keep-unique-work-when-reclaiming-copies
[L39]: lever-issues.md#l39-try-a-delegated-change-in-a-system-copy
[L40]: lever-issues.md#l40-give-one-task-to-a-paired-machine
[L41]: lever-issues.md#l41-coordinate-one-group-across-paired-machines
[L42]: lever-issues.md#l42-prepare-a-claude-code-summary-without-interrupting-the-thread
[L43]: lever-issues.md#l43-read-the-rest-of-an-assigned-answer-on-demand
[L44]: lever-issues.md#l44-load-only-the-crowbaros-guide-the-work-needs
[L45]: lever-issues.md#l45-return-research-to-the-work-that-asked-for-it
[L46]: lever-issues.md#l46-show-available-capacity-before-delegation
[L47]: lever-issues.md#l47-keep-the-goal-through-a-handoff-or-restart
[L48]: lever-issues.md#l48-keep-uncommon-os-actions-discoverable-as-the-catalog-grows
[L49]: lever-issues.md#l49-name-the-reviewer-for-one-assignment-from-the-composer
[L50]: lever-issues.md#l50-have-the-agent-check-its-visual-work-by-default
[L51]: lever-issues.md#l51-explain-a-failed-assignment
[L52]: lever-issues.md#l52-run-commands-in-a-claude-code-review
[L53]: lever-issues.md#l53-choose-a-target-by-verified-access
