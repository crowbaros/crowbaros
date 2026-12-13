# Running the council through Lever

On December 13, 2026 UTC, [the council skill](../../base/desktop/skills/council/SKILL.md)
ran with Lever at `490cb9da2`, OpenCode 2.4.5 and Codex CLI 0.177.1.
Both parent harnesses completed one trial with three answers and another
with the middle review stopped. **The providers were scripted.** The
checks exercised the installed harnesses, the Crowbar tools and the
saved conversations. They did not evaluate a hosted Model's judgment.

## Setup

Each trial used Bubblewrap with a fresh home, a writable sample project,
a new Lever store, the shipped skills mounted read-only and an isolated
network. Only local providers on loopback served the requests. There
was no sign-in.

The sample Git repository contained a function in `limits.py`. The
change replaced `size < 3` with `size <= 3` on line 2. All three briefs
named the same two commits in that repository, `e6161eb062bc` and
`68785d8eaae1`, and asked whether the function accepts three.

The terminal sent **Run the council**. The scripted provider requested
the council skill. OpenCode used its `skill` tool with `id` set to
`council`. Codex advertised the skill and read the shipped manifest
with `exec_command`. Both checks required the skill text in the tool
reply.
The parent called `review_targets` and checked the availability of
`gpt-6.2-sol` with `low`, `high` and `xhigh` effort on the test Codex
instance. It submitted these three choices in order in one `delegate`
call. These were deliberate test choices.

## What the checks established

- Each child ran a read-only Git diff of the two commits. The provider
  saw the expected Model and effort, both lines of the diff, the child's
  own brief marker and no other marker, parent question or sibling
  answer. It saw no Crowbar tools or native collaboration tools.
- The provider held all three requests after the diff. SQLite showed
  three working tasks with distinct child threads and Codex session IDs.
  The check opened and closed a fresh drawer socket twice per child.
  Each `resume` and `review-parent` pair showed that child, its parent
  and the same three working reviews in order. No brief appeared in the
  parent snapshot.
- In the complete trials, the provider finished in order 3, 2, 1.
  In the cancellation trials the parent called `cancel_task` on the
  second task. The other two finished in order 3, 1. The middle outcome
  was `stopped`. It contributed no answer.
- Each parent received one automatic `task-result` turn in submission
  order. It inspected the first answer with `task_result`, which omitted
  the brief. Its scripted reply described the agreement on the boundary,
  the disagreement on intent and any stopped review. It cited each
  child and turn 1. Reopening each child showed the same answer in the
  parent and one delivered group.
- With a sample personal council installed in the shared skills folder,
  then in a separate trial in the harness's own folder, OpenCode loaded
  the personal text and Codex listed only the personal entry. The files
  stayed intact. The [sync tests](../../lever/src/skills.rs) also cover
  a link to the shared skill and a harness linked to the shared folder.

The [socket test](../../lever/tests/suite/codex/groups.rs) uses three
separately configured stub instances. Its scripted parent checks each
requested instance, Model and effort before submission. A missing choice
leaves the task list empty. A matching set yields one combined answer
with the agreeing sources grouped together and the dissenting or
stopped reviewer identified separately. The test reads all three
individual results by task ID.

## Limits

Only [Codex](lever-codex-review-2026-12-13.md) qualifies to take a
read-only review. The [harness checks](lever-review-harnesses-2026-12-12.md)
leave Claude Code, Antigravity and OpenCode unverified as reviewers.
A live council with Claude Opus, Gemini Neon through Antigravity and
GPT 6.3 Astra through Codex remains unverified. No member of that
council was replaced. The [shared account limits](../architecture.md#what-is-not-separated)
apply. No graphical guest ran. Drawer navigation and focus have
[headless GPUI tests](../../apps/shell/src/drawer/render/tests.rs).
