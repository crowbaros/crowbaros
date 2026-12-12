# Lever architecture review: a council of independent reviewers

**Recommendation.** Keep Lever's thread, turn and harness machinery.
Add a task to record one assignment, and let a group return its results in one
turn. The first refactor is to separate the person's choices from starting a
turn. The first proof is a single child whose answer survives a restart.

[Vision](../VISION.md#when-threads-work-together) ·
[Architecture](../architecture.md#delegation-between-threads) ·
[Delivery plan and acceptance tests](../development/lever-delegation.md)

This is a source review of Lever at `3445448ba`. The examples
below describe a proposed interface. No live harness support is inferred
from the presence of an adapter.

## What happens today

Follow a message from the drawer through Lever and back. These are the places
where a second thread changes the problem.

| Step | What to keep | What needs to change |
| --- | --- | --- |
| Identify the caller | [Dispatch](../../lever/src/service/dispatch.rs) distinguishes surface, person and tool traffic. [Bridge calls](../../lever/src/service/mcp_tools.rs) authenticate the owner. [Recorded::tool_caller](../../lever/src/service/record.rs) checks live work and Stop. | A session token can identify the thread without distinguishing a native subagent. Require positive evidence of the main session to launch from MCP. Check again after a delayed confirmation. |
| Choose the thread | [Send planning](../../lever/src/service/ops.rs) resolves a folder, instance, Model, effort and mode. [AccessMode::within](../../libs/crowbar-protocol/src/lever/access.rs) compares some policies. | A fresh thread can take the target's starting access, including Full access. An explicit target must survive catalog refresh, sign-in checks and live session setup without substitution. |
| Begin a turn | [Store](../../lever/src/store/turns.rs) already creates the thread and its first turn in one SQLite transaction. | [Recorder::turn_begun](../../lever/src/service/record.rs) lifts a Stop. Ordinary sends emit a message with no origin, update the last pick and may run a title Model. All three can surprise a person when a skill starts work. |
| Run the harness | [Harness and HarnessFactory](../../lever/src/harness.rs) separate protocol details. [Slots](../../lever/src/service/slots.rs) and [control groups](../../lever/src/cgroup.rs) give each thread its own process lifetime. | [continue_turn](../../lever/src/service/turns.rs) can skip setting a mode when unsupported. Verify effective restrictions before releasing a delegated prompt. Keep new checks inside the adapter interface. |
| Observe the work | [Subagents](../../lever/src/service/subagents.rs) represent work inside a harness. The [drawer](../../apps/shell/src/drawer/render/turn.rs) already folds their activity together. | A native subagent ID names no independent thread. Reuse the presentation. A delegated row targets a real child with its own requests, transcript and Stop. |
| End the work | [Recorder](../../lever/src/service/record.rs) saves turn endings and [the journal](../../lever/src/service/journal.rs) retries failed writes. | A visible ending can precede its durable record. An outliving native subagent can keep working. Deliver only settled, saved results. |
| Resume the parent | [wake](../../lever/src/service/wake.rs) drains the person's queue before [later waits](../../lever/src/service/later/mod.rs). | A later wait can coalesce events. It is consumed before sending and the turn origin is stamped afterward. Collect every task result and allocate the return turn in the same transaction that claims the group. |
| Stop or recover | [Stop](../../lever/src/service/stop.rs) drops queued work and holds waits. [Startup](../../lever/src/store/schema.rs) interrupts unfinished turns and withdraws requests. | An idle parent can still own active children or a pending return. Suppress the return even when Stop has no parent turn to interrupt. Preserve partial results. |

## Three interfaces considered

1. **Wait in the tool.** `review(brief, targets) → answers` is easy for the
   caller. The [bridge](../../lever/src/mcp.rs) processes calls serially and
   uses 30 or 210 second socket timeouts. A slow reviewer, a question or a
   disconnected parent can outlive the call. Recovery still needs a record.
2. **Start and collect separately.** `start(brief, target) → task` and
   `collect(tasks, when) → results or armed` let a caller assemble arbitrary
   groups. Every caller must remember which tasks belong together and arm
   delivery. A crash between launches and collection can strand work.
3. **Submit a group and return once.** `delegate(key, assignments) → receipt`
   accepts one or several independent tasks. The caller knows the briefs
   and targets. Lever owns ordering, cancellation, completion and recovery.
   The trade-off is a second parent turn and fixed membership for this round.

Choose the third interface, with the second design's separate task identities.
It puts the difficult ordering rules in one module shared by all callers.
Later, dependencies can name tasks and a new assignment can reuse a thread.
A skill can run another round without changing Lever. No generic workflow
language, new server, crate or harness protocol is necessary.

## From one request to one answer

Illustrative input to the existing `crowbar` server, using example instance IDs.
A discovery operation first lists eligible local instances and their Models,
effort choices and review capabilities for this project. It exposes no launch
environment. Names here are provisional until the protocol change.

```json
{
  "name": "delegate",
  "arguments": {
    "key": "review-1",
    "assignments": [
      {"instance": "a", "brief": "Review the change for data loss."},
      {"instance": "b", "brief": "Review access changes."},
      {"instance": "c", "brief": "Check the regression tests."}
    ]
  }
}
```

Each assignment may specify a Model and effort. Treat the brief as data,
including text beginning with a slash. The parent supplies the relevant
revision or files. A skill chooses reviewers, scoring, follow-up and synthesis.
The same call serves one non-coding research task without a project.

1. **Admit.** Derive the parent and originating turn. Validate the whole
   request, bounds, target policies and quotas before allocation. Reject
   malformed or unauthorized requests as a unit. Represent a specifically
   requested but unavailable reviewer as an attributed failure, with no
   child launched for it. If none can run, return the reasons immediately.
2. **Record.** In one short transaction, save group membership, ordered
   tasks and each accepted fresh child with its first turn. Store the
   origin alongside the message. Return the group ID and ordered task IDs,
   child IDs where allocated, and refusals. A receipt means accepted work,
   never proof a harness started. Repeating a key with identical input in
   the same parent turn returns the original receipt. Reject changed input.
3. **Start.** After commit, run each launch through existing turn dispatch.
   Do no process or network work inside the transaction. An unavailable
   session or failed launch ends just that member. Return promptly to the
   loop. The parent may continue and end its turn. No status polling.
4. **Settle.** Record results against the assigned turn, never the latest
   text in the thread. Keep a task active while a related request, native
   helper or harness continuation remains. Track those continuations
   explicitly. A later human follow-up cannot replace the result. For
   ambiguous completion, show interruption and allow inspection. Only
   saved terminal outcomes count toward group completion.
5. **Return.** When all members settle, queue one automatic turn on the
   parent with ordered, attributed outcomes, bounded excerpts and links
   to full records. Mark truncation and treat answers as untrusted material.
   The parent Model synthesizes, including failures and disagreement.
   The return never claims that a Model has actually finished the synthesis.

For example, C finishes, B fails, and A asks the person a question. The
parent shows one answer, one failure and one request. If the person stops A,
the return contains A stopped, B failed and C's answer. If the person stops
the parent instead, C's answer stays readable and no return starts.

## What must survive a restart

Use the [existing SQLite store](../../lever/src/store/schema.rs). The following
are logical records, with proposed keys. Keep transcripts in the turn tables.

| Record | Facts to retain | Constraint |
| --- | --- | --- |
| Group | ID, parent thread and turn, caller key, canonical request identity, delivery state, optional return turn | Unique key within the originating turn. At most one return turn per group. |
| Task | ID, group and position, brief, requested and effective target, folder and access ceiling, state, timestamps, failure or result reference | Unique position per group. Preserve refused members. A result keeps its source even after a new assignment. |
| Child work | Task ID and child thread and turn numbers, including any attributable continuation | A child turn belongs to at most one task. One active assignment per child. |
| Attachment | Child and current parent, distinct from the immutable task origin | At most one controlling parent, no cycles. Detaching ends control without rewriting history. Derive from the original link until promotion ships. |

A task goes from starting to working to done, failed, stopped or interrupted.
A refusal needs no working state. Waiting for the person is visible while a
task is active. A group goes from collecting to ready to delivered. Stop can
suppress an undelivered return. Interrupted work can hold the group for a
person to resume. Index active work by parent and by child. Reconcile affected
groups on transitions and on startup. Avoid scanning history on every wake.

**Two commits matter.** The first creates the children with the links. The
second conditionally claims a ready group and creates the parent's result
turn with its origin. Roll either back as a unit. A failed ending stays
pending until the journal saves it. Reconcile a terminal child whose result
was not yet recorded when Lever exited. The guarantee is at most one
recorded automatic return per group. An external action cannot be made
exactly once by a SQLite transaction.

| Interruption | Required outcome |
| --- | --- |
| Before acceptance commits | No visible group, child or prompt. Retry with the same key. |
| After allocation, before a prompt or acknowledgement | Startup marks ambiguous work interrupted. Offer explicit recovery, never silently resend. |
| After results commit, before the return | Reconstruct pending delivery. Hold across restart for explicit recovery. Keep a stopped group suppressed. |
| After the return commits, before its answer | Show the existing interrupted return. The person can continue it. Never allocate another automatic turn for that group. |
| Stop while storage is unavailable | Stop live work from in-memory ownership, inhibit launches and returns, retry saving the hold and report the storage failure. Startup holds unresolved groups. |

### The lifetime of an attachment

A parent finishing its turn leaves its children running. A person can
steer a child within its assignment. Queue a new message until the
result is fixed. A follow-up in the child's ordinary thread leaves
the first result intact. While attached, enforce the access ceiling
on every turn. A task Stop targets its assigned work. A parent Stop also
covers later work in still-attached children. Global Stop includes independent
threads too. Apply these rules even when there is no active parent process.

Archive stops attached work, suppresses outstanding returns and keeps
the record. Restoring visibility cannot relaunch work. Refuse deletion of
an active branch. Keep an idle parent until its attached children
have been deleted or made independent. A removed child leaves an unavailable
result in the parent. Any excerpt already delivered in a parent turn belongs
to that record. Never reconstruct a deleted transcript from cached metadata.
Follow the existing [deletion contract](../../lever/README.md#archive-and-delete)
for harness copies.

## Authority and limits

- **Protect every entry point.** Use authenticated bridge ownership and the
  live turn, including revalidation after confirmation. A person-socket request
  can itself originate in a thread. Apply the same restrictions to identified
  thread callers there. A typed caller must distinguish the person, a thread
  and Lever's own return. No message text, role or caller-supplied ID grants
  authority. Decline ambiguous main-session identity for delegation.
- **Check twice.** Resolve the enabled instance, project policy and exact
  target at admission. Verify the actual folder, Model, effort and access
  before dispatch. Enforce the ceiling again on moves, retries and continuations.
  If the parent tightens access, stop affected work before permitting an
  incompatible continuation. A person can select a compatible mode. A child
  cannot opt out of its ceiling. A move of the parent preserves ownership
  and must recheck where pending results may be sent.
- **Independent reviews.** Give each a fresh session and only the assignment
  plus applicable instructions and project context. No inherited thread
  history, ambient desktop context, shares, allowances or sibling answers. Withhold
  the Crowbar bridge for a reviewer that needs no tools from Lever. Otherwise
  restrict discovery and dispatch, including [history reads](../../lever/src/thread_read.rs),
  waits, secondary delegation and mutating actions. Built-ins are assembled
  in the bridge too. Restrict the owner's native subagents equally.
- **Honest guarantees.** Require evidence of a compatible read-only policy
  for a read-only assignment. A Plan label alone is insufficient. Codex has
  a [structured policy](../../lever/src/codex/access.rs). Check each of the
  [registered adapters](../../lever/src/factory.rs) separately. A writable
  shared folder, external tools and the [common OS account](../architecture.md#what-is-not-separated)
  preclude promising private files or an immutable revision. Report the
  observed revision and uncertainty. A stronger claim needs a verified copy
  or other enforcement. Shares stay with their thread. YOLO is machine-wide.
- **Exact council roster.** Report a requested member as unavailable if
  the adapter cannot establish the required capabilities. Never silently
  substitute another instance, Model or effort. A skill written for another
  environment needs a CrowbarOS path before it can use this interface.

### What Antigravity proves

Lever has a dedicated [Antigravity dialect](../../lever/src/antigravity/mod.rs).
Google's official CLI owns every Model call through `agy acp`. The
[signed-in checks](../development/antigravity-authenticated-2026-12-12.md)
exercised Model and effort changes, permission requests, a bridge call and
Stop. [Steering](../development/antigravity-steering-2026-12-12.md) showed
that a prompt can end while a command continues under the next prompt.

Lever can show [native worker requests and reports](../development/antigravity-worker-rows-2026-12-12.md)
on the owning thread. A [returning Swarm worker](../development/antigravity-returning-worker-2026-12-12.md)
can make another request on a later turn. A launch or a report cannot prove
the worker has stopped. A conversation ID read from disk grants no authority.

Two questions remain for delegation. Can the bridge distinguish a call from
the main session from one made by its helpers? Can Lever verify a read-only
policy for the reviewer and its helpers before sharing the brief? A token
shared by the thread and a Plan turn that happened to make no edits leave
both questions open. Until each is answered, withhold that capability.

## Placement in the code

Keep decisions in a private delegation module under
[Lever's parts](../../lever/src/service/). It accepts typed requests and
observed changes, and returns the next work to do. The loop owns execution.
Factor the existing send path into preparation, transactional recording and
dispatch of a recorded turn. Share those steps with ordinary sends. Keep
transient readiness in memory and use the store for recovery. No second
scheduler or parallel transcript.

- [Dispatch](../../lever/src/service/dispatch.rs) and [the bridge](../../lever/src/service/mcp_tools.rs)
  translate requests. Keep tool names, wire types and origins in
  [crowbar-protocol](../../libs/crowbar-protocol/src/lever/). Use the existing
  confirmation rules for changing tools. Never auto-allow delegation as a read.
- [Wake](../../lever/src/service/wake.rs) runs ready work after ending retries
  and queued messages. Share the idle check with later waits, including
  history loads, captures and requests. Give both sources fair turns.
  No runnable work means no immediate poll timeout. A disabled instance
  keeps results pending. Stop, archive and harness loss use the same ownership
  decisions. The delegation module never calls those higher steps.
- [History](../../lever/src/service/record_parts.rs) and live events carry the
  same bounded rows. Include active groups when the launch turn falls outside
  the newest page. Rebuild on reconnect using the existing [sequence rules](../../lever/README.md#messages).
  Update [list broadcasts](../../lever/src/server.rs) on meaningful changes.
  Count actual working threads once. Keep the parent visibly waiting without
  inventing a running harness turn. Open just the selected child's record.
- Keep [the shell's live and replay paths](../../apps/shell/src/agent/wire.rs)
  and [terminal rendering](../../lever/client/src/render.rs) consistent.
  Distinguish assigned work and returned results from messages the person
  typed. Add no new compositor contract for the first council.
