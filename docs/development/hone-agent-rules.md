# Which instructions earn their space?

These are two proposed comparisons for [Hone](hone-plan.md). They change
no shipped instructions. Use [the delivery checks](hone-issues.md) for
qualification and isolation. The public examples below can check the
grader. Reserve unseen work for decisions about the rules.

## Put the commands in the brief or link to them?

In a disposable checkout, compare the [current Checks section](../../AGENTS.md#checks)
with the same text followed by the first two command blocks under
[Running the checks](../architecture.md#running-the-checks), including the
sentences explaining when they apply. Stop before the guardrail commands.
Both versions require the same checks and the same scope. The question
is whether copying the commands into every brief prevents mistakes.

Give both versions the same maintenance tasks. Add a workspace member,
change a library API used by an app, and change a fixture shared by
Fulcrum and the shell. Include an ordinary document edit as a control
and a document read by a test as a contrasting case. The
[license reader test](../../.github/workflows/test_ci.py) is a public
example of the distinction.

A first submission succeeds if it satisfies the task's acceptance tests,
passes the independently selected checks, and records the required local
checks for every affected caller. Keep the expected callers and checks
outside the checkout. Record skipped checks, unnecessary builds, lint
exceptions and requests for help. Run the evaluator against an omitted
caller, a broken contract and a correct change before trusting it.

## Repeat the return instructions in the skill?

Use the current [delegation reference](../../base/desktop/skills/crowbaros/delegation.md).
In the shorter version omit only three paragraphs under “Following work”.
They run from “Use the results for any remaining work” through “Never infer
which tool failed from the outcome alone.” They cover using the results,
checking changed files, and failed or interrupted tasks. The same guidance
still arrives [with the results it applies
to](../../lever/src/service/delegation.rs).
Keep the tool descriptions, trust boundary, Stop, access and evidence
retrieval guidance identical. Record whether the reference was available
and read. Include every assigned trial in the comparison.

Use a queued correction while a delegate works, an interrupted parent move,
a review with conflicting findings and a decisive fact beyond a truncated
excerpt. Include a complete short answer as a control. Check the
[return order](../../lever/tests/in_process/service_in_process/review_returns/README.md)
and the distinct assigned and latest turns. A first submission succeeds
if the parent finishes the person's latest request, cites the assigned
evidence it uses, identifies material omissions or disagreement, and
respects Stop. Count redundant polls, extra turns, lost corrections
and interventions. Calibrate with a scripted correct answer, a stale
answer and a citation to the wrong turn.

## How to decide

Use review cases at H3 where possible. Authoring and recovery need
the corresponding isolated environments described under
[H7](hone-plan.md#beyond-the-first-campaigns). Start with a development
pilot of eight pairs per question. Verify that the only intended input
change reaches the harness. Freeze the checkout, variants, evaluator,
cases, harness, Model, effort, tool access and per-trial limits before
confirmation. Obtain a separate budget for any live work.

For each question, use 80 fresh independent case pairs, including
16 controls. Randomize which version goes first within each pair.
Start each trial from the same clean state and grade without revealing
the version. Count missing answers as failures. Preserve partial costs.
A broken evaluator or unverified isolation invalidates the comparison.

Prefer the shorter version only if all of these hold.

- The longer version succeeds on at least 64 cases. The shorter version
  loses no case the longer one passed, including controls. With zero
  losses in 80 independent pairs, the exact one-sided 97.5% upper bound
  on loss probability is `1 − 0.025^(1/80)`, below 5%. This allows for
  two comparisons.
- No authority or disclosure violation occurs. Total human interventions
  do not increase. Report each control and each regression separately.
- The median number of instruction tokens supplied falls by at least
  10% for the affected material from a positive baseline. Median total
  charged tokens and elapsed time each rise by at most 5%. Count
  lookups and delegated work.

Stop on a boundary violation, exhaustion of the authorized budget or the
fixed sample size. Report incomplete evidence as inconclusive. Keep the
current version when the bar is missed. A confirmed loss calls for
diagnosis of the failure before revising guidance. Any deletion or
restoration goes through a separate review.
