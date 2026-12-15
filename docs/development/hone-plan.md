# Hone

**How should the Agent review a change to CrowbarOS?** Start with a
defect we can reproduce. Give the Agent the change that introduced it,
without the answer. Does a review skill help it find the defect? Does the
same skill cause it to report a problem in a correct change? Can we spend
the same amount on a better review?

Hone is the planned development facility for answering questions like
these. The first useful result is a decision that another developer can
check. Keeping the current approach or dropping a proposed feature counts.

**Status — planned.** Start with [H0](hone-h0.md). No backend has
qualified. No Hone campaign has established a gain. The
[Lever council trials](lever-council-2026-12-13.md) showed how installed
harnesses delivered and stopped reviews with scripted providers. Whether
three reviewers find more real defects is open. The
[live council](lever-council-isolation-2026-12-14.md#two-live-councils)
also checked delivery and cancellation. Neither trial establishes a
baseline for everyday use.

[Vision](../VISION.md#hone) · [Terms](../../GLOSSARY.md#hone) ·
[Architecture](../architecture.md#hone) · [Research](../research/hone.md) ·
[Deliveries](hone-issues.md)

## How to adjust Lever’s defaults

Build with [Lever’s defaults](lever-plan.md#defaults-for-building-lever)
from the start. [Anthropic](../research/hone.md#anthropic--recheck-the-reason-for-each-intervention)
and [OpenAI](../research/hone.md#openai--help-the-agent-choose-and-finish)
give us a starting point while we have no product history. Hone can
change that guidance as evidence accumulates. No Lever delivery waits
for an experiment.

1. **Freeze what we actually built.** When a question matters, record
   the revision and the guidance, tools, access, effort and limits that
   reached each participant. Keep unknowns visible. H0 qualifies the
   machinery. H1 preserves the conditions. H2 checks whether the cases
   can distinguish better reviews from worse ones.
2. **Establish a baseline for that question.** At H3a repeat the unchanged
   Lever setup on paired defects and correct changes. Report variation
   separately by harness, Model and version. Use a matched direct harness
   run to investigate Lever’s contribution where possible. A first
   measurement applies only to that workload.
3. **Challenge one choice.** At H3b and H3c try omitting, simplifying or
   adding guidance, or spending the same budget differently. Check both
   whether it reached the Agent and whether the person got the intended
   result. Keep required checks, authority and explicit choices fixed.
4. **Decide within scope.** At H3d keep the default when the result is
   inconclusive. Adopt a change through ordinary review after fresh
   confirmation against the declared quality, cost and attention limits.
   Link the evidence from the affected plan and delivery. Record what
   would retire the change. Recheck after a relevant Model, harness or
   workload change. A finding about reviews cannot settle desktop work.

## Principles

1. **Start with the person's goal.** Measure whether they got what they
   needed, how long it took and how much work they had to do.
2. **Require evidence.** An explanation suggests a test. Independent
   observations support a claim.
3. **Let the incumbent win.** Try removing, simplifying and combining
   guidance. Prefer the simplest strategy among those shown to meet the goal.
4. **Keep knowledge in scope.** Preserve where it came from, who may use
   it and the conditions under which it helped.
5. **Make context earn its place.** A long reference may settle the
   question. A short instruction may interfere. Test both.
6. **Revisit workarounds.** Keep the original failure and a way to check
   whether a new Model, harness or environment still needs the remedy.
7. **Protect evaluation.** A candidate cannot change the test of its own
   success. Investigate how a winner earned its score.
8. **Keep the person in charge.** A correct refusal can be a successful
   outcome. A higher score never confers permission.
9. **Account for research itself.** Count attention, time, money, compute
   and maintenance. Set a budget and a reason to stop.
10. **Test Hone too.** Compare its methods with simpler alternatives under
    equal conditions. Retire work that no longer helps.

## What we will build first

Hone runs alongside the [product milestones](../VISION.md#what-we-build-first).
It must help deliver CrowbarOS. No product milestone waits for Hone.
The [delivery plan](hone-issues.md) defines the work through H3. Each
later stage needs evidence to justify the next investment.

| Stage | What a developer can do | Evidence needed to move on |
| --- | --- | --- |
| H0 | Follow one review from a frozen case to a rescored result | Qualify or reject Inspect AI against the same requirements a substitute must meet |
| H1 | Plan, run, resume, inspect, score, compare and report a bounded experiment | Deterministic checks distinguish a change in behavior from a broken trial |
| H2 | Measure reviewers against known defects and controls | The benchmark detects meaningful differences at an affordable repetition count |
| H3 | Decide what guidance to supply and how to spend a review budget | A reproducible engineering decision, or a specific measurement defect to repair before optimizing |
| H4 | Ask an Agent to propose and test changes to a lab-owned review skill | Independent confirmation against manual and simple search baselines |
| H5 | Test whether earlier experiments help solve unfamiliar problems | Compare the same method with and without access to prior work |
| H6 | Compare methods for improving the Agent | A better method earns its place under equal research budgets and independent grading |
| H7 | Investigate operating system work in a real CrowbarOS environment | Independently observed outcomes justify a particular OS or harness change |
| H8 | Offer a person a proven, optional improvement on their own terms | Demonstrated personal value, clear authority, recovery and an affordable operating cost |

H0–H3 exclude a daemon, continuous learning, autonomous campaigns, a
general memory service, native workbench, distributed runners, registries,
group administration, Model training, a plugin system and changes to
installed components. A graphical guest needs a specific question that
requires one. The laboratory, a future researcher and an installed
capability can have different implementations.

## Whose work

The eventual beneficiary is the person. The first research belongs to the
CrowbarOS project. That distinction determines what may be studied.

| Research domain | Who decides | What belongs there |
| --- | --- | --- |
| CrowbarOS | Project maintainers through ordinary review | Public or synthetic cases, authorized contributions, reference environments and reviewed evidence |
| Personal | The person | Their goals, authorized experience, private evaluations, inferred preferences and local capabilities |
| Group | Explicitly designated members under the group's rules | Shared project or organizational knowledge, with its own membership and access limits |

The three rows are examples of one rule. A temporary collaboration, a
project or a larger organization can each have a domain. Group
administration comes later. A person can belong to several groups or none. Each domain sets its own
objectives, sources, permissions, retention, publication rules, compute,
network, storage and spending limits. Start with local operation. A fully
local workload must be able to run disconnected. Joining a group gives it
no access to personal research. Leaving ends access to its restricted work.
Personal work outside that scope stays with the person.

Choose the governing domain and permitted sources **before** collecting
experience. When scope is unclear, keep the material restricted at its
source. Derived skills, summaries, indexes and results inherit all relevant
restrictions. A separate budget needs separate authority. External inference
requires permission for the provider and the data involved. No automatic
reporting, federation or publication of personal work.

To share a discovery, isolate the hypothesis, construct an authorized public
or synthetic reproduction, derive and test a candidate independently and
review the exact outgoing material with those entitled to authorize it.
Removing names alone cannot establish permission. Include provenance,
license, conditions, baseline, costs, failures, uncertainty and reproduction
steps where permitted. Distinguish claims from independent replications.
A recipient can test an optional capability locally before adopting it.
Ordinary system updates and required security fixes retain their own rules.

## What may change

Hone may investigate any of the following under the applicable authority.
Experimenting in a copy grants no right to deploy the result.

| Question | Alternatives worth testing |
| --- | --- |
| What should the Agent see? | Supply a reference, let the Agent find it, defer it, summarize it or start fresh. Test memory construction separately from retrieval and use. |
| What guidance helps? | Add, simplify, combine or remove system-generated advice. Preserve the person's words, project requirements and provider boundaries. Propose edits to someone else's instructions for their approval. |
| When does a skill help? | Measure availability, discovery, correct and missed activation, inappropriate activation and outcome separately for each harness and Model. |
| Which tools belong? | Compare general tools, specialized interfaces, descriptions, deferred discovery, a tested program and no addition. Build executable candidates in isolation. Access remains independently enforced. |
| Where should we spend compute? | Compare Models, effort, inference location, output and context budgets, repeated attempts and delegation. Show real deadlines, remaining limits and whether work can resume. Honor explicit selections. |
| Who should do the work? | Compare one thread, discretionary delegation, fixed teams and independent reviews. Vary scope, context and division of work. Deliver an explicitly requested council as requested. |
| How much checking helps? | Compare timing, frequency and independence of discretionary checks. Preserve required acceptance tests, permission checks and independent promotion decisions. |
| Can the environment help? | Try prepared dependencies, copies, persistent workspaces, indexed source, shared state, real desktop controls or clearer resource information. |
| How should the Agent work with a person? | In personal research only, compare interruptions, timing of questions, explanations, previews and expressions of uncertainty. Let the person inspect and correct inferences. |

Never optimize engagement, dependence or persuasion. Never suppress
uncertainty, avoid hard cases or steer a person toward easier goals to
raise a score. Keep source and scope visible for influential instructions,
skills and knowledge. Record observed use separately from what was supplied.
The Model's recollection alone cannot establish either.

## How a claim earns trust

### Before a run

Write the decision the result could change. For exploration, follow leads
and examine development failures freely within the budget. For confirmation,
freeze the hypothesis, intervention, cases, primary outcome, other limits,
comparison method, minimum useful effect, acceptance and stopping rules
before the run. A change prompted by the results starts another experiment.

Use the relevant references. Compare the stock harness, essential context
alone, current CrowbarOS choices, the best validated strategy and another
use of the same resources. Keep mandatory instructions and permissions
constant. Vary one factor when attributing a cause, then test combinations.
For a native harness comparison, match the conditions through Lever and
document differences that prevent attribution.

Give development cases to the researcher. Keep validation answers and
traces out of candidate generation. Reserve fresh, independently controlled
cases for final confirmation. Record exposure, including repeated access
to aggregate scores. Rotate compromised cases. Keep a public reference
suite and a separate supply of fresh cases. Public history can be familiar
to a Model even when the runner withholds the fix.

### During a run

Use the cheapest environment that can safely establish the claim. A replay
can check a scorer. A scripted provider can check delivery. Live decisions
need a live Model. A repository, a real Lever thread, an isolated Linux
environment, a complete guest and physical hardware answer different
questions. Branch from equivalent clean starting states. Declare any
persistent state being studied.

Verify the intervention reached the executor, including children, and
check that the outcome actually changed. Repeat unchanged trials and,
for generated artifacts, repeat construction as well as reads. Pair cases,
interleave strategies and record provider conditions and timing. Run timing
trials serially when contention would change the answer. Track behavioral
drift with reference cases. Record hidden or unverifiable settings as unknown.

Use the strongest available check of the result. Prefer regression tests,
state inspection and real workflows. Check visual outcomes where necessary.
Calibrate independent Model judgments against human review. Revisit
decisions when subsequent use reveals regressions. Track missing results
and include failures in the account of all attempted work.

### After a run

Report per-case outcomes, effect sizes and uncertainty. Recompute totals
from the records. Compare variation, room to improve and the smallest
useful difference. Repetitions of one case do not create new independent
cases. Account for repeated comparisons, selection and early stopping.
Confirm winners on fresh evidence, examine regressions and challenge
shared assumptions with independent alternatives, including a fresh start.

| Finding | What it licenses |
| --- | --- |
| Improved or regressed | A supported directional claim within the tested scope |
| Equivalent | A supported claim within predeclared tolerances |
| Inconclusive or budget exhausted | No conclusion about equivalence |
| Confounded | Describe the observation and withhold causal attribution |
| Invalid | Exclude from inference, retain the reason and account for the cost |
| Infrastructure, evaluation or intervention failure | Identify which part broke before retrying. Keep these distinct from a valid trial in which the Agent failed. |

Count parent, children, retries, failed attempts, verification and overhead.
Report cost per successful outcome alongside completion rate. With no
successes that ratio is undefined. Distinguish metered charges, subscription
use and estimates. Include time to completion, active human attention,
interruptions, corrections, rework and available CPU, GPU, memory and
storage measurements. Keep the separate tradeoffs visible.

Estimate how often the improvement would need to be used to pay for
discovery and upkeep within its likely lifetime. A shared capability and
a personal one can have very different answers. Explicitly funded research
can also be valuable for what it teaches. Stop or redesign when variation
obscures the gain, the goal is met, transfer fails, costs outweigh plausible
benefits or the original problem disappears.

## Beyond the first campaigns

These are hypotheses. A negative answer can end a line of work.

- **H4 — Can an Agent improve a skill?** Once H3 yields a trusted
  measurement, let it inspect development evidence and propose changes
  to one lab-owned text artifact. Compare manual tuning, random search,
  greedy hill climbing, removal, Propose–Probe–Compose and combinations
  under matched budgets. Keep the incumbent eligible and allow abstention.
  Require human review before taking changes outside the laboratory.
- **H5 — Does experience transfer?** Retain permitted research history
  from H0. At H5 test autonomous reuse. Store the situation, change,
  observed contrast, uncertainty, failure and scope. Allow no lesson.
  Compare fresh starts with accumulated experience on unseen cases, other
  projects and changed Models. Measure discovery cost and harmful transfer.
- **H6 — Can Hone become a better researcher?** Let competing methods
  change opportunity selection, hypotheses, search, measurement proposals,
  allocation, consolidation and stopping. Hold starting state, budgets,
  final tests and decision authority outside their control. Compare the
  improvements they find. Sustained gains remain an open question.
- **H7 — Can the OS make work easier?** Extend to app use, trees versus
  pictures, error recovery, configuration, installation and building
  software in Studio. Verify the resulting state independently. Bring a
  reproducible OS improvement through ordinary project review. A focused
  investigation can happen earlier when its environment exists.
- **H8 — What should a person keep?** Offer proven capabilities separately.
  A person can set goals or allow discovery of recurring difficulties.
  Minimize collection. Separate explicit instructions from inference.
  Show what influenced a choice, let the person correct or delete it,
  propagate deletions to derivatives and prevent recovery from reviving
  forgotten material. Test recovery, rollback and operation with learning
  disabled. Resolve storage and cross-harness access before shipping.

If the person allows Hone to suggest its own investigations, rank
opportunities by how often they arise, the likely benefit, risk and cost
of testing. Stay within the person's budget. A recommendation can be to
leave things alone. For consequential work, prefer a procedure that can
be reversed and specify who may adopt it. Restoring an earlier strategy
must preserve the person's subsequent choices.

Keep Models fixed in the first comparisons. Investigate local classifiers,
routing, retrieval, distillation or training only if simpler approaches
leave a measured gap and the data and compute are authorized. Reconsider
a native workbench after observing real use of reports and existing viewers.
