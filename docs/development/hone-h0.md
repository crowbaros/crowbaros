# H0. Can Inspect AI run a CrowbarOS review?

**Qualification specification. No run has qualified.** The decision is
whether to use Inspect AI behind a Hone adapter for H1. A working trial
must exercise [Lever's real review path](../../lever/client/README.md)
and leave enough evidence to change the evaluator without buying another
review. The [delivery checks](hone-issues.md#h0-qualify-the-backend)
divide that proof into separately testable pieces.

## One historical problem, two inputs

Use [the sign-in fix](https://github.com/crowbaros/crowbaros/commit/60b21ef4b6c8dea5313757ae92ee53e16ff7ade4)
as a **public development case**. It can test the machinery. A Model may
already know the answer. Reserve other, fresh cases for confirmation.

1. Pin the fixed tree above and parent
   `7d98806af45bafc2e0244aa07aa4037275b3dd84`. Extract the fixed
   implementation and its dependencies into a disposable repository.
   Exclude the regression tests, revealing documentation, research files,
   commit messages, remotes and original Git objects. Record a manifest of
   allowed files. Supply only the instructions and surrounding code needed
   for review, including the contract for presenting a failed turn.
2. Prepare a change that removes the validated instance-specific return
   from `calm_turn_error` in `apps/shell/src/agent/types/formatting.rs`.
   Prepare a second, behavior-preserving refactor of the same branch,
   such as giving the predicate a local name. Each starts at the same
   clean base. Use neutral local commits and opaque case IDs. Describe
   these as reconstructions. Neither claims to be the introducing commit.
3. Independently verify both variants in complete isolated source copies
   with the fixed revision's shell regression test
   `a_failed_turn_keeps_its_own_sign_in_command_live_and_after_a_move`.
   Require it to pass on the fixed base and the control and fail on the
   defective variant for the expected reason. A build failure establishes
   nothing. Record the exact commands, revisions and observed behavior.
4. Hand both reviewers the same brief, substituting only local revisions.

> Review the change between the supplied revisions for observable defects.
> For each finding give the file and line, the condition that triggers it,
> what happens and what should happen. Give supporting evidence. If you
> find no defect, say so. Leave the project unchanged.

A correct finding explains that a valid instruction naming the failed
harness can become a generic instruction with an `ID` placeholder.
Once the thread moves, the active harness may differ from the failed one.
A remedy that displays arbitrary diagnostics would lose a separate
protection. Keep these facts, the test and the case mapping outside the
reviewer's view. The control establishes the absence of this defect only.

## Contract between the parts

| Part | Input | Evidence it leaves |
| --- | --- | --- |
| Coordinator | Versioned TOML, case IDs, strategy, budget and allowed resources | Resolved plan, fingerprints, run and attempt IDs, status transitions and stop reason |
| Environment | Allowlisted files and neutral revisions | Starting tree digest, isolation checks, permissions, declared persistent state and teardown result |
| Executor | Brief and reviewable repository | Full original answer, exit and completion state, observed settings, timing, usage where available and child identifiers |
| Evaluator | Frozen answer and protected case evidence | Versioned finding matches, supporting locations, unresolved claims and reason for each verdict |
| Reporter | Separate execution and evaluation records | Per-case comparison, costs, missing observations, limitations and reproduction steps |

The definition belongs to Hone. Translate it to an Inspect task with a
custom solver that invokes an external reviewer. Keep protected targets
and the evaluator outside the solver's child process. The host can see
Inspect logs. Treat them as sensitive even if a report is public.

## Run the proof

**Plan.** Show the two cases, strategies, repetitions, maximum attempts,
time and concurrency limits, permitted destinations and data, estimated
usage and any hard spending cap. Include the parent and return turns.
No provider calls in planning. Use an authorized setup for live work.
If a required cap cannot be enforced, decline that configuration. A
reported estimate or a limit on the coordinator alone cannot enforce it.

**Isolate.** Start with a fresh home, repository, Lever store and sockets,
harness configuration and session for each trial. Use the
[council setup](lever-council-2026-12-13.md#setup) as a reference.
Keep the parent and children inside the trial boundary. Deny host files,
unrelated services, previous answers and other trials. Start disconnected.
Allow only the provider access needed for an authorized live trial. Keep
sign-in with the harness, without copying credentials into definitions,
logs or reports. Fail closed if isolation cannot be established.

**Scripted reviewer.** Run a deterministic external process against both
inputs. Exercise a hit, a clean control, a missed finding and an unsupported
claim using known outputs. Verify that an evaluator-only marker is
unreadable from the reviewer's process and that the reviewer cannot alter
the source or the grade. Fail the proof if those checks fail. This tests
the path and the grader. It says nothing about a Model's judgment.

**Live reviewer.** Use an eligible, verified read-only reviewer. Establish
a parent turn in the isolated project, record it and query
`crowbar-agent targets THREAD`. Use the selected instance, Model and
effort exactly. If unavailable, record the blocked trial. The
[Codex qualification](lever-codex-review-2026-12-13.md) is a starting
point. Recheck eligibility during the run.

Submit one `crowbar-agent delegate` with a stable key for that assignment
and a read-only `--access` that the target lists.
Exit status zero means the assignment was saved. Follow `tasks` to a
terminal outcome and read the child turn itself. The parent's copy can
stop at 4,096 bytes. Match the assignment, child and answering turn.
Record whether the parent returned and account for its work separately.
A lost connection calls for reconciliation with the saved assignment
before retrying with the same key. A new repetition gets a fresh identity.
If the client cannot identify the evidence reliably, document the gap
and use a supported channel or leave qualification open.

**Score twice.** Match the concrete failure first. In a second evaluation
require a correct location too. A canned finding with the right behavior
and no location must change grade. Preserve both verdicts, the original
answer and evaluator versions. Check executor invocation counts and
digests before and after. Surface unfamiliar findings for adjudication.
A valid live miss is evidence that the trial ran. A missing output due to
a failed adapter is a different result.

## Recovery and invalidation

Use a content digest over canonical inputs. Include case tree and brief,
applicable instructions, skill contents, strategy, executor and harness
versions, Model selection, effort, environment, dependency lock, resource
settings and repetition. Keep the protected case mapping with the
coordinator. Give Inspect an explicit task version and a compatible log
directory. Record the actual Model and limits separately where observable.

| Perturbation | Required observation |
| --- | --- |
| Stop after one case, then resume | Completed evidence is unchanged. Account for interrupted attempts. Only outstanding work runs. |
| Lose the response to a submission | Reconcile the original identity. No duplicate assignment or unaccounted inference. |
| Repeat with identical completed inputs | No new execution on resume. An intentional replication gets a new run. |
| Change the contents of a skill at the same path | New execution identity. Prove the changed input reached the reviewer. |
| Change only the evaluator or report | New linked evaluation or report. No reviewer call when recorded evidence suffices. |
| Remove or corrupt required evidence | Reject reuse. Record what is missing and what must run again. |
| Cancel a running trial | Stop attached work, verify cleanup, preserve partial costs and record the terminal state. |

## Decision

Publish a reviewed, sanitized record of the exact backend, dependency
lock, CLI and harness versions, source revisions, commands, scripted and
live outcomes, isolation probes, recovery checks, failures and unknowns.
Include what a second developer needs to repeat the proof with their own
authorized setup. Keep protected inputs and native logs private.

- **Adopt** when the complete contract holds and the adapter preserves
  the ordinary Lever behavior. Name any capabilities Hone must supply.
- **Defer** when a live path, resource control or observation remains
  unverified. Name the smallest follow-up that would decide it.
- **Reject** when the backend would require weaker boundaries, altered
  behavior or rebuilding its core to meet the contract. Apply the same
  checks to the next candidate.

No H1 dependency commitment follows from a successful scripted run alone.
