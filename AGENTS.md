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
  CrowbarOS and the earlier plans "the Fedora blueprint" and "the substrate
  vision".
- [`docs/archive/`](docs/archive/) is history. Where it disagrees with the
  vision, the vision is right.
- A decision that is hard to reverse amends the vision, which says what
  CrowbarOS does, or the architecture guide, which says how it is built, in the
  pull request that makes the change. Its reasoning goes in that pull request.
- Dated validation records and evidence logs stay as written. New results get a
  new record.
- When changing what Lever gives the Agent, follow the
  [Lever defaults](docs/development/lever-plan.md#defaults-for-building-lever).
  They apply to prompts, shipped skills, tools and delegated work.

## Branches and pull requests

- Claim an issue before you start work on it. It is free when its only
  assignee, if any, is the person you work for, and no open pull request
  names it. Assign it to them with
  `gh issue edit <n> --add-assignee <their login>`. When someone else holds
  it, ask the person you work for before you start.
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

## Checks

- CI is [`.github/workflows/ci.yml`](.github/workflows/ci.yml). It runs on every
  pull request and every push to `main`, and on `main` as each week starts.
  A failure then is a week of Void's updates meeting `main`: whoever sees it
  first fixes it, before other work. Its `changes` job decides which jobs
  a change needs, and `CI passed` passes when they all do. `CI passed` is the
  one check `main`'s ruleset requires. A change to docs alone runs only those
  two.
- Before you push code, run the format check, lint, and tests below for each
  crate you changed, and any crate that calls an API you changed (`cargo fmt
  --all --check`, `cargo clippy --locked --all-targets --all-features -p <pkg>
  -- -D warnings`, `cargo test --locked --all-features -p <pkg>`). CI runs them
  for every affected crate in the workspace, so leave the rest to it. Don't
  build Base, or a crate you did not touch, to check a change CI covers.
- CI's `changes` job reads the root Cargo workspace (`Cargo.toml`) to select
  only the jobs a change can affect: `Lab scripts`, `Rust` (Lever, Base's
  services, and non-GPUI libraries), `Interface` (the GPUI apps and
  `crowbar-ui`), and `Compositor` (Fulcrum, which keeps its own Cargo project
  and lockfile). The `Rust` and `Interface` jobs run `cargo fmt
  --all --check`, `cargo clippy --locked --all-targets --all-features -- -D
  warnings`, and `cargo test --locked --all-features`. `Compositor` runs the
  format check, lint, and tests with default features and with
  `--features nested` (`.github/workflows/compositor.yml`). Each job uses
  Cargo dependencies cached from `main`. A crate added to the workspace must
  pass the format check, lint, and tests.
- Architecture and static guardrails: keep dependencies within the layers in
  [`docs/architecture.md`](docs/architecture.md), opt every workspace crate
  into `[workspace.lints]` via `[lints] workspace = true`, format with the
  single root [`rustfmt.toml`](rustfmt.toml), and use `#[expect(..., reason =
  "...")]` rather than `#[allow]`. CI's `Guardrails` job runs `cargo fmt --all
  --check`, `cargo deny check` (root [`deny.toml`](deny.toml) and
  [`compositor/deny.toml`](compositor/deny.toml)), `cargo machete` (both
  workspaces), and `cargo test --locked -p xtask` (layering and config hygiene).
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
- A bug fix comes with a test that fails without the fix.
- CI cannot draw a window or run the graphical guest, so the lab checks are
  the person's to ask for, never a gate on a pull request. An agent runs
  `lab/void/compositor_check.py`, `lab/void/desktop_check.py`, or captures of
  an app only when the person it works for asks. If you run one, show what it
  wrote (the compositor check's evidence log, the desktop check's
  `desktop.log` and `results.json`, or the captures) in the pull request, and
  say which `main` commit it ran on.
- While you iterate, run the quickest thing that can fail: the component's
  own tests (`cargo test` in its directory, or the `test_*.py` beside a
  script), and a lab check with `--no-build` when only the check itself
  changed ([the lab guide](lab/void/README.md)).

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
- Allowed: doc comments on public API, license headers, and tool directives (noqa, @ts-expect-error) with a short reason or issue link.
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

A fix with no test lets the bug come back unseen. Flag a fix to code that adds
no test which fails without it. A fix to docs alone needs no test.

### Decisions

The [vision](docs/VISION.md) and the [architecture guide](docs/architecture.md)
are the plan of record, so the next person builds on them. Flag a change to
what CrowbarOS does, or to how it is built, that departs from one of them
unless the same pull request amends it. A refactor or a fix that keeps both
needs no amendment.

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

### Triage labels

The five default roles, each label named after its role: `needs-triage`,
`needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See
`docs/agents/triage-labels.md`.

### Domain docs

Single-context: `GLOSSARY.md` at the repo root. Decisions live in the vision
and the architecture guide. See
`docs/agents/domain.md`.
