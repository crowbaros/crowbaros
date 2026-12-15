# What Hone should test

A review skill might catch a defect one Model misses and distract the
next Model from the same change. The [Hone plan](../development/hone-plan.md)
therefore gives additions and removals the same burden of proof. The
published results here motivate experiments. None measures CrowbarOS.
The Anthropic and OpenAI guidance informs [Lever’s starting defaults](../development/lever-plan.md#defaults-for-building-lever).

## Google Research — Harness²

[Paper, version 1](https://arxiv.org/abs/2610.14224v1) ·
[Released implementation](https://github.com/google-research/harness2/tree/6868817518876de8fd170c6a8354daca273b6191)

Harness² holds the executor Model fixed. It runs the baseline, proposes
changes independently to general procedure and domain practice, runs
both proposals on the problem and composes a harness from the observed
differences. It then runs the composition. A separate improvement process
can consult earlier harnesses and lessons in the domain. An executor
starts without other tasks' histories. Evaluation scores are withheld
during refinement.

Three observations guide the first campaigns.

- **Choose how to express knowledge.** On WorkBuddy-Bench with Gemini
  3.5 Flash and OpenCode at parallel budget five, removing skills from the
  refined harness cost 5.3 points on average, scripts 3.7 and grouped
  prompt components 1.5. Table 6 removes each group separately after
  optimization. These effects cannot be added or attributed to memory
  alone. Test a narrow situation, a discoverable skill and a deterministic
  operation against simpler alternatives. Check missed and spurious
  activations. Avoid storing the previous case's conclusion as a rule.
- **Separate experience from execution.** At budget one in Table 3,
  removing the improvement library cost 3.1 points on WorkBuddy-Bench
  and 1.8 on JobBench for the tested configuration. The
  [library](https://github.com/google-research/harness2/blob/6868817518876de8fd170c6a8354daca273b6191/harness2/core/library.py)
  can store the chosen component tree with a cue, lesson and evidence.
  The [reflection instructions](https://github.com/google-research/harness2/blob/6868817518876de8fd170c6a8354daca273b6191/harness2/core/prompts.py#L1126-L1155)
  permit confounding and no entry. H5 must test whether keeping and
  consulting a lesson improves future work, including the cost of reuse.
- **Test the selector.** In Figure 14 a selector chose a result scoring
  55 when a candidate scored 95. Another editor supplied a mistaken
  assumption and a checker that passed three times. Other regressions
  involved a failed judge and work unrelated to the measured outcome.
  Retain every candidate, challenge shared premises and check the grader.
  Google's [selection pool](https://github.com/google-research/harness2/blob/6868817518876de8fd170c6a8354daca273b6191/harness2/core/selection.py#L92-L105)
  excludes the baseline. Hone keeps it eligible and permits abstention.

The paper's limitations and future work leave long-term library maintenance,
transfer and adaptive spending open. Include the cost of editors, probes,
selection and reflection. Compare against spending that budget on the
original problem. An experiment on a finite stream cannot establish
sustained recursive progress.

## Anthropic — recheck the reason for each intervention

[Unhobbling agent harnesses](https://claude.dev/blog/unhobbling-agent-harnesses/) ·
[Context engineering](https://claude.dev/blog/the-new-rules-of-context-engineering-for-claude-5-generation-models/) ·
[Verification](https://claude.dev/blog/how-the-claude-code-team-thinks-about-verification/)

Anthropic reports removing over 80% of Claude Code's system prompt for
certain Models without measurable loss on its coding evaluations. In
separate toy support-desk experiments, repeating an order lookup added
about 23% to cost per ticket and reviewing every tool call added about
89%, without an observed accuracy gain. Mandatory delegation added about
55% compared with making a specialist available. A displayed but
unenforced countdown also changed completion rates. These are specific
interventions and workloads. They supply no universal context budget,
team size or expected saving.

Preserve facts only the person or environment can supply. Test removing
obsolete direction one change at a time. Before removing a discretionary
check, recover the failure that led to it. Compare single-thread work
with genuine delegation choices. Keep explicit requests, independent
verification and permissions intact. Supply accurate time, cost and
continuation information where available.

The published [prompt audit](https://github.com/anthropics/skills/blob/c82f95bc9d46711013adb11f692bcd915f559ce0/skills/claude-api/shared/prompt-audit.md),
[harness audit](https://github.com/anthropics/skills/blob/c82f95bc9d46711013adb11f692bcd915f559ce0/skills/claude-api/shared/harness-audit.md),
[evaluation audit](https://github.com/anthropics/skills/blob/c82f95bc9d46711013adb11f692bcd915f559ce0/skills/claude-api/shared/evals/eval-audit.md)
and [hill-climbing guide](https://github.com/anthropics/skills/blob/c82f95bc9d46711013adb11f692bcd915f559ce0/skills/claude-api/shared/evals/eval-hillclimb.md)
give procedures to test. Measure baseline variation, headroom, the minimum
worthwhile effect and whether the mechanism engaged. If a Model builds a
memory store, rebuild it repeatedly with unchanged instructions. Repeated
reads of one build miss variation between builds. Keep a fresh final check
apart from the scores used to choose a winner.

## OpenAI — help the Agent choose and finish

[Rethinking skills and prompts for GPT-6 Astra](https://developers.openai.com/blog/rethinking-skills-and-prompts-for-gpt-6-astra)
describes two ways that extra direction can cost context. A crowded
Codex catalog can shorten skill descriptions, making the right skill
harder to pick. A broad trigger can then load an entire workflow for a
task that needs one fact. Start with distinctive descriptions, a short
entry point and references opened for the task at hand. Apply the same
test of relevance to project instructions.

OpenAI also describes Astra stopping after a first implementation or
waiting for permission it already has. Say what completion looks like,
which work can proceed and which decision belongs to the person. For
example, a reviewer may finish reading a change and report a defect.
Repairing it is a different assignment. A request to repair and test a
defect in a disposable copy still has work left after the first edit.

These are recommendations for a particular Model and product. Test
discovery and completion separately for each harness and Model. Include
nearby tasks where a skill should stay idle and cases where stopping is
correct. Neither article establishes how often these failures occur here.

## Evaluation infrastructure

**[Inspect AI](https://inspect.aisi.org.uk/)** is the first backend to
qualify. Version 0.3.297 is a reference for reproducing the initial
probes. An external solver can call a process while Inspect records samples
and scores. Its [bridge](https://github.com/UKGovernmentBEIS/inspect_ai/blob/b0a495330a9284fb6a43ef1924a3351f98c99f13/docs/agent-bridge.qmd)
can change generation settings. Establish the ordinary Lever path first.
[Rescoring](https://github.com/UKGovernmentBEIS/inspect_ai/blob/b0a495330a9284fb6a43ef1924a3351f98c99f13/src/inspect_ai/_eval/score.py)
depends on retained outputs. [Limits](https://github.com/UKGovernmentBEIS/inspect_ai/blob/b0a495330a9284fb6a43ef1924a3351f98c99f13/docs/setting-limits.qmd)
depend on observed usage and can overshoot. Treat native logs as private
and let Hone identify external files and enforce authorized budgets.

**[Harbor](https://github.com/harbor-framework/harbor/tree/5e117052dfa4a6262c93fc5d5655473b0ce38969)**
is a candidate when repair or full environments need it. In 0.28.0 the
[separate verifier](https://github.com/harbor-framework/harbor/blob/5e117052dfa4a6262c93fc5d5655473b0ce38969/docs-mintlify/tasks/separate-verifier.mdx)
and [regrading path](https://github.com/harbor-framework/harbor/blob/5e117052dfa4a6262c93fc5d5655473b0ce38969/src/harbor/trial/regrade.py)
show how to judge a saved deliverable in a fresh environment. A new
verifier needs all its inputs retained. A live state that was never
captured cannot be recovered by rescoring. Verify each adapter's access
and network behavior before using it. A stock adapter's assumptions about
isolation may change the behavior we want to study.

### What the preliminary probes establish

In a local scripted check with Inspect, two isolated external processes
returned labels. A second grader required a source location and rejected
both saved answers without another invocation. In a separate resume probe,
changing an external file left the earlier result reusable until its digest
participated in the task version and log location. Harbor's configuration
check accepted a separate verifier for regrading and rejected shared and
omitted modes in the minimal example. No hosted Model, real Lever review
or full Harbor campaign ran in these probes. [H0](../development/hone-h0.md)
must supply a reproducible project record before adopting a backend.

### Other references

Use [SWE-bench](https://github.com/SWE-bench/SWE-bench) as a reference
for historical repair cases and independent tests. Compare
[OpenAI Evals](https://github.com/openai/evals) for reusable evaluations,
[Promptfoo](https://github.com/promptfoo/promptfoo) for configuration
comparisons and [Braintrust](https://www.braintrust.dev/) for navigating
experiments. These are design references. No integration is planned in H0.
