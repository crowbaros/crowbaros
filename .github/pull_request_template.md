<!-- Title: a conventional commit in plain language, such as
"fix(base): a build that stopped partway no longer leaves a root the next build trusts".
It becomes the commit on main. See AGENTS.md. -->

## Problem

<!-- What is wrong or missing, in a sentence or two. -->

## Change

<!-- What this does about it. One pull request does one thing. -->

## Verification

<!-- What you ran and what you saw. "Tests pass" alone is not enough.
Name anything you could not run. CI boots Base on main after the merge. If you
ran a lab check or took captures, add what it wrote and which main commit it
ran on. -->

## Guardrail exceptions

<!-- "None", or each exception this adds: an entry in an exceptions list or a
row in a generated table under xtask/, a looser deny.toml or clippy.toml, or
an #[expect] for a workspace lint. For each: the pattern it leaves, why, and
what following the pattern would take. The person accepts or refuses each one
here before the merge. See AGENTS.md. -->

<!-- If an agent did the work, end with its model and harness. -->
