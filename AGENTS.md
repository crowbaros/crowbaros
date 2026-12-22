# CrowbarOS

CrowbarOS is a small operating system on Void Linux with an agent built into
it, always at the person's side. Two people build it, Jim Martin and Jason
Alexander, each working with coding agents. This file is the standard both
sides hold.

## Ground rules

- The [vision](docs/VISION.md) is the plan of record. Read it before work that
  changes what CrowbarOS does. The [README](README.md) has the repository map.
- The [architecture guide](docs/architecture.md) says where a change goes. Read
  its [patterns to follow](docs/architecture.md#patterns-to-follow) before you
  add a crate or a dependency between crates, a socket or a message, an act on
  the machine, a call to an outside program, a name another program reads, or
  code that only tests use.
- Write with the terms in the [glossary](GLOSSARY.md). Call the project
  CrowbarOS.
- A decision that is hard to reverse amends the vision, which says what
  CrowbarOS does, or the architecture guide, which says how it is built, in the
  pull request that makes the change. Its reasoning goes in that pull request.
- Dated validation records and evidence logs stay as written, except to drop
  citations of documents the repository no longer keeps. New results get a new
  record.
- When changing what Lever gives the Agent, follow the
  [Lever defaults](docs/development/lever-plan.md#defaults-for-building-lever).
  They apply to prompts, shipped skills, tools and delegated work.
- Before changing anything a person sees or does, read the
  [design system](DESIGN.md) and the [craft guide](docs/design-craft.md),
  and follow them. That covers layout and color, and also wording, focus,
  keyboard paths, motion, feedback, errors and empty states, in the shell,
  the apps, Studio and what Fulcrum draws. `DESIGN.md` takes precedence
  where CrowbarOS defines specific tokens, layout, or component rules; the
  craft guide sets the defaults everywhere else.

## Check UI/UX changes

For a change to what a person sees or does, check the result against the
[design system](DESIGN.md) and the [craft guide](docs/design-craft.md).
Start with the
[desktop feature map](lab/void/README.md#check-a-desktop-change).
Choose the shortest route that reaches the changed behavior. Run one
check at a time from the repository root.

- [Studio Settings appearance](lab/void/README.md#review-an-appearance-change) — `lab/void/desktop_check.py --only appearance`
- [Agent drawer](lab/void/README.md#review-a-drawer-change) — `lab/void/desktop_check.py --only drawer`
- [Editor](lab/void/README.md#review-an-editor-change) — `lab/void/desktop_check.py --only editor`
- [Screenshot](lab/void/README.md#review-a-screenshot-change) — `lab/void/desktop_check.py --only screenshot`
- [Recording](lab/void/README.md#review-a-recording-change) — `lab/void/desktop_check.py --only recording`
- [Viewer](lab/void/README.md#review-a-viewer-change) — `lab/void/desktop_check.py --only viewer`
- [Launch performance](lab/void/README.md#measure-launch-performance) — `lab/void/launch_timing.py --only editor,viewer` or `--only launcher`
- [Typing, clicks and scrolling in Editor](lab/void/README.md#measure-interaction-performance) — `lab/void/interaction_timing.py --output .lab/before.json`

For launch speed, time the same apps in the same order on each revision.
Run `lab/void/launch_timing.py compare BEFORE.json AFTER.json` and report
the sample count, first launch, median change and range for each mode.
Use `--repeat BASELINE2.json` to check changes against baseline variation.

For interaction changes, repeat with `--output .lab/after.json` and run
`lab/void/interaction_timing.py compare .lab/before.json .lab/after.json`.
Use `--repeat BASELINE2.json` to compare medians and p95. Keep the same
workload and verify the visible result before claiming an improvement.

Graphical checks run locally and are optional unless asked for. Open the
numbered captures in the printed run directory in order. Check focus,
readability, clipping and whether the controls and feedback match each
step. Compare the same frames before and after a fix. Use a recording
for motion and timing data for speed.

Report the input, what you saw and any states you could not reach, even
when the checks pass. For pull request evidence use a fresh build, the
tested revision, its base on `main` and relevant results from the evidence
log or `desktop.log` and `results.json`. Keep local paths and machine
details out of public evidence. Use `--no-build` only to try driver edits.

## Branches and pull requests

- Before working on an issue, check it with
  `python3 .github/workflows/issue_check.py <number> <their-login>`.
  [Claim it](docs/agents/issue-tracker.md#claiming-an-issue) for the
  person you work for when available. Ask them before taking work
  someone else holds.
- `main` changes only through a pull request from a short-lived branch.
- Commit locally as you go. Push, open a pull request, or merge only when the
  person you work for asks.
- One pull request does one thing, with everything that thing needs: code,
  tests, and docs.
- **Squash merge.** The pull request title becomes the one commit on `main`, so
  write it as a conventional commit that states the outcome in plain language:
  `fix(base): a build that stopped partway no longer leaves a root the next build trusts`.
  The scope is the area: `base`, `compositor`, `shell`, `agent`, `lever`, `apps`,
  `studio`, `lab`, `hone`, `design`, `vision`, `ci`.
- Fill in the [pull request template](.github/pull_request_template.md). Under
  Verification, say what you ran and what you saw, and name what you could not
  run. End with the model and harness that did the work.
- Once asked to merge, merge when the `CI passed` check is green, then delete
  the branch.
- CI in github runs again on `main` after every merge, and catches two changes that pass
  alone but fail together. When `main` fails, fixing it comes before other
  work: the person whose merge came last opens a pull request with the fix and
  a test.

## Establishing correctness

Before writing tests for deterministic logic, identify the properties
that must hold across its input domain.

Choose the strongest practical way to establish them:

1. Formal verification for well-defined invariants that can be
   mechanically proven at reasonable cost.
2. Property-based testing for large input spaces where formal
   verification is impractical.
3. Example-based tests for specific behavior, regressions and
   readable specifications.
4. Integration and end-to-end tests for behavior that depends on
   other components or external systems.

When several example-based tests differ only in their inputs, ask
whether a single property expresses the behavior they share.

Verify the production implementation. State assumptions explicitly.
Never weaken a property to satisfy the verifier.

Every bug fix must include a check that fails without the fix.

A proof establishes only the property it states. Review the
specification as carefully as the implementation.

## Checks

- CI is [`.github/workflows/ci.yml`](.github/workflows/ci.yml). It runs on every
  pull request and every push to `main`, and on `main` as each week starts.
  A failure then is a week of Void's updates meeting `main`: whoever sees it
  first fixes it, before other work. Every run checks the workflow and its
  [classifier](.github/workflows/classify.py) in `What changed`. The classifier
  selects the other jobs, including tests that read a changed document.
  `CI passed` is the check `main` requires.
- Before pushing code, run the [crate checks](docs/architecture.md#running-the-checks)
  for each crate you changed and each caller of an API you changed. Leave
  unrelated crates and Base to CI.
- [Guardrails](docs/architecture.md#lints-and-formatting) owns formatting for
  both workspaces, dependency checks and the `xtask` suite. Rust, Interface
  and Compositor lint the test targets and what ships. The
  [classifier guide](docs/architecture.md#the-ci-classifier) explains which
  changes run which tests.
- A failing guardrail names the pattern the change left. Fix the code: put it
  where the pattern says. When that is beyond the task, keep working: add the
  narrowest exception that lets the check pass, write its reason in the entry,
  and list it under Guardrail exceptions in the pull request with what
  following the pattern would take. An exception is an entry added to an
  exceptions list or a row added to a generated table under `xtask/`, a looser
  `deny.toml` or `clippy.toml`, or an `#[expect]` that quiets a workspace
  lint. The person accepts or refuses each one at the pull request, and it is
  not merged until they have.
- CI boots Base on `main` alone, never on a pull request. Its
  `Base boots` job runs `base/void_base.py check` on GitHub's runner, with
  KVM, after a merge that changes `base/`, `compositor/`, `lever/`,
  `libs/`, or an app Base ships, and as each week starts.
  Its logs are the run's `base-boot-logs` artifact. A boot that fails on
  `main` is fixed first, as above. An agent runs the check itself when the
  person it works for asks, and need not report it. It also runs the check
  without being asked when the `Base boots` job itself stops working, since
  GitHub does not support a VM inside its runners: then show the check's
  `.lab/base/boot-<time>.log` and open an issue.
- Run `python3 .github/workflows/verify.py -p <package>` when changing a crate
  with `#[kani::proof]` harnesses or its dependencies; CI's `Verify` job
  enforces it on affected crates under `CI passed`
  ([formal verification guide](docs/development/formal-verification.md)).
- While you iterate, run the quickest thing that can fail: the component's
  own tests (`cargo test` in its directory, or the `test_*.py` beside a
  script), and a lab check with `--no-build` when only the check itself
  changed ([the lab guide](lab/void/README.md)).
- When developing on a running CrowbarOS machine, use `base/crowbar_dev.py`
  to bootstrap the native toolchain and live-apply changes without rebuilding
  an image ([Developing CrowbarOS on CrowbarOS](base/README.md#developing-crowbaros-on-crowbaros)).
  Use `base/crowbar_dev.py nested` or a local VM to test Fulcrum changes
  without disrupting the active session.

## Hone research

- Follow the [plan](docs/development/hone-plan.md), [delivery checks](docs/development/hone-issues.md)
  and [architecture](docs/architecture.md#hone). Use the `hone` scope for
  the facility. A change to another component keeps that component's scope.
- Keep deterministic checks in CI. A research question does not authorize
  live inference, spending, sharing data or running a guest. Respect existing
  lab rules and the research domain's limits.
- Keep raw runs, protected answers and personal settings out of Git and CI
  output. Review a research claim against its baseline, uncertainty and
  scope. Distinguish scripted, replayed and live work. Preserve negative
  results and link any correction to the original record.
- Use research to resolve consequential uncertainty. A Hone run is never
  a general requirement for a pull request.

## Comments

- Do not add code comments unless explicitly asked.
- Never leak our conversation, prompt, or iteration history into code comments or PR descriptions ("added this", "changed from", "previously", "as requested", "now uses X instead of Y"). Write for readers who have not seen our conversation.
- Do not add comments that restate the code, explain a change, or justify a decision. If the reasoning matters, put it in the pull request, which becomes the commit message.
- If code needs a comment to be understood, rewrite the code instead.
- Allowed: doc comments on public API, contract doc comments on `#[kani::proof]` harnesses, license headers, and tool directives with a short reason or issue link.
- If lint fails on comments, fix the code. If you can't, stop and ask.

## The repository is public

- Anyone can read the code, its whole history, the issues, the pull requests,
  and the CI logs. Never put a secret, a key, an address on our networks, or
  anything about our homes or machines in a commit, an issue, a pull request,
  or a test's output. Each commit carries its author's Git email.
- A pull request from anyone outside the two of us runs CI only after one of
  us approves it. Read its changes first, and `.github/workflows/` most
  closely.
- CI runs only on GitHub's runners. Never connect a self-hosted runner: it
  would run strangers' code on our machines.

## Code Review Rules

### Public repository

Anyone can read every commit, pull request, and CI log, and history keeps what
a later commit deletes. Flag a secret, a key, an address on our networks, or a
detail of our homes or machines, in the change or in what a test prints. Safe:
placeholder names such as `example.org`, QEMU's own guest addresses, and
secrets read from the environment at run time.

### Bug fixes

A fix with no check lets the bug come back unseen. Flag a fix to code that adds
no check which fails without it. A fix to docs alone needs none.

### Decisions

The [vision](docs/VISION.md) and the [architecture guide](docs/architecture.md)
are the plan of record, so the next person builds on them. Flag a change to
what CrowbarOS does, or to how it is built, that departs from one of them
unless the same pull request amends it. A refactor or a fix that keeps both
needs no amendment.

### Design

The [design system](DESIGN.md) and the [craft guide](docs/design-craft.md)
keep every surface consistent. Flag a change to what a person sees or does
that departs from them, such as a token not in `DESIGN.md`, a second primary
action, or a control a keyboard cannot reach, unless the pull request gives
the reason or amends `DESIGN.md`.

### Guardrail exceptions

The checks hold the architecture only while their exceptions stay rare, and
each one is the person's to accept. Flag a change that adds an entry to an
exceptions list or a row to a generated table under `xtask/`, loosens
`deny.toml` or `clippy.toml`, or adds an `#[expect]` for a workspace lint,
when the pull request does not list it under Guardrail exceptions with its
reason, or when the code could have followed the pattern in this change. An
entry removed, or a table that shrinks, needs neither.

## Releases

Nothing is released or deployed yet, so there is no CD. Record the release
process in this section before the first installable image is published.

## Agent skills

### Issue tracker

Issues live in GitHub Issues on `crowbaros/crowbaros`, through the `gh` CLI. See
`docs/agents/issue-tracker.md`.

### Issue status and labels

The CrowbarOS project board's **Status** field is the workflow record. Use
`Backlog` for remaining work that is not scheduled, `Ready` for one of the
small number of unassigned issues that can be claimed, `In progress` for work
with a current owner, `In review` when an open pull request carries the work,
and `Done` when the issue is complete and closed.

Labels describe durable facts about an issue, such as `bug`, `enhancement`,
`documentation`, `accessibility`, `question`, `tracker`, `deferred`, an area,
or a Wayfinder type. They do not describe who should work on an issue or what
stage it is in. Use assignees for ownership, linked pull requests for review,
and native issue dependencies for blockers.

File every issue under the tracker for its area. When you change a blocker or
an issue closes, update the board's **Blocked by** column for the issues it
affects, as [Keeping blockers current](docs/agents/issue-workflow.md#keeping-blockers-current)
says.

Do not add or restore workflow labels such as `needs-triage`, `needs-info`,
`ready-for-agent`, `ready-for-human`, `human-review`, or `wontfix`. Use the
project status, an issue comment when context is needed, and GitHub's close
reason instead. See `docs/agents/issue-workflow.md`.

### Domain docs

Single-context: `GLOSSARY.md` at the repo root. Decisions live in the vision
and the architecture guide. See
`docs/agents/domain.md`.
