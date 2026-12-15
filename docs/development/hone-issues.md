# Delivering Hone

The [plan](hone-plan.md) defines the goals and what remains open. The
[Hone tracker #1098](https://github.com/crowbaros/crowbaros/issues/1098)
holds the six H0 deliveries. Start with H0a and H0b in parallel. Open
later stages only when their prerequisites hold.

Use [sub-issues and native dependencies](../agents/issue-tracker.md)
for the **Needs** relationships. Add links here. Claim work under the
[repository rules](../../AGENTS.md#branches-and-pull-requests). Each row
states one independently verifiable outcome. Split work if the checks
can land separately. Keep code, tests and instructions together. Record
what ran, what was simulated, what remains unknown and the evidence
needed by the next delivery. Add a new record for each investigation.

## H0. Qualify the backend

Use the [qualification specification](hone-h0.md) throughout. The first
two pieces can proceed independently against its deliverable contract.
Keep the implementation small enough to replace.

| ID | Needs | Outcome and acceptance check |
| --- | --- | --- |
| [H0a · #1099](https://github.com/crowbaros/crowbaros/issues/1099) | None | **Reproduce a historical failure.** Prepare the two isolated inputs, brief and protected checks. Demonstrate the expected failing and passing behaviors and verify that no answer or later history reaches the reviewer. |
| [H0b · #1100](https://github.com/crowbaros/crowbaros/issues/1100) | None | **Rescore an external review.** In an isolated Python environment under `hone/`, translate a minimal TOML experiment into an Inspect task. Use canned answers, two graders and an invocation counter. Reload from disk and demonstrate a changed verdict without another execution. Include locked setup instructions in `hone/README.md` and route deterministic tests through the CI classifier. |
| [H0c · #1101](https://github.com/crowbaros/crowbaros/issues/1101) | H0a, H0b | **Run the reconstructed change through the adapter.** Capture conditions and full outputs for a scripted process on both cases. Check isolation from the grader and working tree integrity. Produce per-case evidence with no network or paid dependencies at execution. |
| [H0d · #1102](https://github.com/crowbaros/crowbaros/issues/1102) | H0c | **Recover without stale results.** Exercise the interruption, cancellation, digest, corruption and rescore matrix with a scripted executor. Keep earlier records intact. |
| [H0e · #1103](https://github.com/crowbaros/crowbaros/issues/1103) | H0c | **Observe a real Lever assignment.** Check selection, retry identity, Stop, full child answer and parent accounting through supported interfaces. Test with scripted providers in CI where feasible. Record separately what an authorized live run establishes. |
| [H0f · #1104](https://github.com/crowbaros/crowbaros/issues/1104) | H0d, H0e | **Decide on Inspect AI.** Repeat the relevant recovery checks through Lever. Record adoption, rejection or the exact missing evidence. Provide commands and a sanitized result a second developer can challenge. |

H0d and H0e can proceed together. A missing provider is a recorded limit
on H0e. It cannot become a simulated pass for H0f. Start H1 only with a
qualified backend.

H0 checks that the adapter preserves the ordinary review and its evidence.
Keep the full child answer separate from the excerpt the parent received.
If the parent fetched more, record what it could see at each step. A
scripted retrieval test and a live qualification run answer different
questions. Neither establishes the [first review baseline](hone-plan.md#how-to-adjust-levers-defaults).

## H1. Run a campaign locally

Use ordinary Python modules and the standard library where practical.
Lock the backend and any justified scientific dependencies independently
of Base and the Void lab. The names below describe CLI operations. Settle
the command spelling with its implementation.

| ID | Needs | Outcome and acceptance check |
| --- | --- | --- |
| H1a | H0f, backend qualified | **Define and preview a run.** Validate versioned TOML cases, workloads, environments, strategies and experiments with Markdown briefs. A plan lists the resolved matrix, upper bounds, permissions, estimates and unknowns without starting a trial. Reject missing references and ambiguous scope. |
| H1b | H1a | **Run and resume a matrix.** Support repetitions, local concurrency limits, exclusive resources, stop and bounded retries. Test clean copies, interrupted writes and stable identity across restarts. Honor authorized resource ceilings including attached work. |
| H1c | H1a | **Inspect and rescore retained evidence.** Read a frozen example without the original backend. Compare grader versions. Refuse a grade when a required artifact is missing. Keep native logs usable in the backend viewer. |
| H1d | H1b, H1c | **Compare and report.** Produce structured output, Markdown and optional standalone HTML. Recompute totals from trial data. Display measurement uncertainty, invalid trials, costs and missing data. Separate observation from interpretation. |
| H1e | H1d | **Verify the instrument.** In offline CI detect known improvements, regressions, equivalence, inactive interventions, evaluator failure, exposure of protected material and recovery errors. Check that unrelated changes leave Hone jobs idle and Hone alone requires no guest boot. |

Keep local state in `.lab/hone/runs/<run-id>/`. A run holds resolved
definitions, a versioned JSON manifest, trial directories with JSON Lines
events and original artifacts, linked evaluations, measurements and
reports. Write state atomically. Finalize attempts separately. Keep
mutable caches outside the record. A later SQLite index must be rebuildable.
A developer must be able to inspect, export and recompute a result without
a server. The [architecture](../architecture.md#hone) governs access.

For a Lever run, distinguish what Lever offered, what the harness made
visible and what the Agent used. Check that H1 can represent a skill
offered but unread, a shortened description and a harness that gives no
evidence of use. Retain the applicable guidance and limits for each
participant within the approved scope. Missing evidence stays unknown.

## H2. Qualify the review benchmark

| ID | Needs | Outcome and acceptance check |
| --- | --- | --- |
| H2a | H1a | **Prepare a pilot.** Aim for ten historical defects, five controlled variations and five reviewed controls. Verify each independently. Document how to capture an authorized fresh case without collecting unrelated work. |
| H2b | H1c, H2a | **Adjudicate findings.** A missed known defect, incorrect finding, duplicate and unresolved new finding have distinct records. Regrade earlier outputs after a reviewed correction. |
| H2c | H1e, H2b | **Establish sensitivity.** Repeat unchanged and deliberately weakened strategies. Confirm activation, inspect grader errors, quantify variation and headroom, choose repetitions and separate development, validation and protected confirmation. Expand or repair the suite if it cannot detect a worthwhile difference. |

Recover the introducing change and its original context where possible.
The [buffered wait](https://github.com/crowbaros/crowbaros/pull/833)
and [last diagnostic](https://github.com/crowbaros/crowbaros/pull/1005)
are leads to qualify. A fix alone does not establish the introducing
revision. Label reconstructions, synthetic variations, public examples
and fresh cases separately. Keep related variants in the same partition.
Account for a Model's possible exposure to public history.

Allow deliberate capture during development. Preserve the observable
failure, starting revision and eventual acceptance test with permission.
Keep fresh material protected until release is authorized. Never copy a
private thread into a case by default. Add unfamiliar projects to test
transfer. Follow review with repair, where the deliverable is a patch
tested in an independent copy.

## H3. Decide how to review CrowbarOS

| ID | Needs | Outcome and acceptance check |
| --- | --- | --- |
| H3a | H2c, sensitivity demonstrated | **Establish the first review baseline.** Freeze and repeat the implemented Lever defaults on paired cases and controls. Record what each reviewer and parent could see, variation and total costs. Compare direct harness runs where conditions match. |
| H3b | H3a | **Decide what to supply.** Compare required guidance alone, current and concise guidance, supplied versus discoverable architecture, vision and glossary, then a targeted review skill. Isolate effects before combining them. |
| H3c | H3b | **Decide where to spend compute.** Compare one reviewer, higher effort, repeated attempts, more context, optional delegation, an explicit council and independent verification. Measure equal budgets and best quality within separately declared ceilings. Report unsupported combinations. |
| H3d | H3b, H3c | **Record the decision.** Publish sanitized, dated research findings through project review. State the recommended action, scope, negative findings and limitations. Invite independent replication. If sensitivity is inadequate, return to H2 before H4. |

For H3b test the diff, nearby source, repository, relevant issue and
permitted history, prior reviews, skills and learned procedures only
where they cannot reveal answers. Distinguish access, consultation and
effect. Keep required policy fixed. A strategy that needs other access
belongs in a separately labeled experiment.

For each strategy report known defects found and missed by severity,
false and duplicate reports, location accuracy, actionable evidence,
unresolved claims, time to verify and cost per confirmed defect. Show
counts and denominators. A run finding no defects still has a cost.
Preserve the final report and underlying independent findings so we can
distinguish discovery from selection. A reviewer may find a real defect
outside the answer key. Adjudicate it independently before updating a
benchmark version.

### Which Lever choices to test

Choose the comparison that could change the next decision. Run only
the comparisons needed to settle that question.

| Choice | Compare under the same authority | What would reveal a problem |
| --- | --- | --- |
| [Answers](lever-issues.md#l43-read-the-rest-of-an-assigned-answer-on-demand) | Short return alone, optional further reading and the full assigned answer within a declared budget | A confirmed finding appears late in the child answer but disappears from the parent’s report. Check retrieval, duplicated reads, retained evidence and cost. |
| [Skills](lever-issues.md#l44-load-only-the-crowbaros-guide-the-work-needs) | One guide against a precise description and references on demand | A relevant skill is missed, a nearby task triggers it unnecessarily or a crowded catalog hides the distinction. Record availability, visible description, activation and outcome separately. |
| [Returns](lever-issues.md#l45-return-research-to-the-work-that-asked-for-it) and [goals](lever-issues.md#l47-keep-the-goal-through-a-handoff-or-restart) | A generic summary against a return tied to the remaining goal. Vary the completion condition separately. | The parent stops after a fact arrives, loses a correction on handoff, asks again for granted access or continues past a required decision. Count a correct stop as success. |
| [Capacity](lever-issues.md#l46-show-available-capacity-before-delegation) and [limits](lever-issues.md#l26-show-and-limit-resource-use-by-project) | Same enforced resources with and without a relevant planning signal in an isolated trial | Avoidable refusals, idle time, abandoned work or spending beyond the declared limit. Separate unknown usage from zero. |
| [Discovery](lever-issues.md#l48-keep-uncommon-os-actions-discoverable-as-the-catalog-grows) | Direct tools against deferred discovery on supported harnesses | A rare action becomes unreachable, a wrong tool is selected or extra lookups erase the saving. Include ordinary tasks needing none of those tools. |
| Verification and delegation | Required checks alone against additional checks. Separately compare one reviewer, higher effort, discretionary help and a requested council. | Repeated lookups, duplicate findings, unnecessary interruptions or more work without more confirmed defects. Preserve all required checks in each arm. |

Use H3 for comparisons the review cases can support. Test continuing a
repair, desktop actions and recovery in a copy when those environments
exist under [H7](hone-plan.md#beyond-the-first-campaigns). Check outcomes
independently. A prompt containing the right words proves delivery alone.

[Two proposed instruction comparisons](hone-agent-rules.md) cover the
engineering checklist and the guidance a parent gets with a result.
They include controls and decision thresholds for a future campaign.

### A first comparison

Take a qualified H2 workload. Hold the harness, Model, effort, instructions,
tools, review brief and limits fixed. Offer a lab-owned review skill in one
arm only. Verify its availability and record when it was read. Compare all
assigned trials, including those where the reviewer ignored it. Comparing
only the reviews where it was read would let the reviewer's choice of
cases bias the result.

Use the difference in confirmed defect detection on paired cases as the
primary measure. Before running, use H2 to set a minimum useful gain,
acceptable increases in false reports, attention and cost, and a stopping
rule. Report outcomes on controls separately. Repeat on fresh cases before
recommending broader availability. If the skill never reached the harness,
repair the experiment. If it was available but rarely used, investigate
discovery before rewriting the procedure.

### What to keep

Give each report a question, revision, method, per-case observations,
uncertainty, representative failures, limitations, resource account,
decision and reproduction steps. Preserve native logs privately. Use
the backend viewer for individual traces and report comparisons across
runs. Give another developer enough public material to reproduce the
public comparison with their own authorized setup. Record differences
instead of requiring both developers to run every trial.

## Propose another investigation

An issue should name the decision, the uncertainty, a baseline and a
candidate, evidence that would change the decision, relevant domains,
access and budget constraints, and when to stop. Link related cases and
prerequisites. A useful result might justify a separate change to Lever,
a skill or the lab. It confers no authority to apply that change.

Keep [H4–H8](hone-plan.md#beyond-the-first-campaigns) as research questions
until the preceding evidence supports concrete work.
