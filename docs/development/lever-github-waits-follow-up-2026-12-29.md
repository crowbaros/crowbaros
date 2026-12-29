# What wakes a thread watching a pull request

On December 29, 2026, the [nine GitHub wait cases](lever-github-waits-2026-12-29.md)
passed on each of `52bbe13ed8`, `b8f7aa1291` and `28d3dae497`. The
base on `main` was `5c058ac3f7`. Each run used Codex CLI 0.180.0,
Claude Code 2.1.358, OpenCode 2.6.7 and Antigravity 1.6.5 with
a scripted Model and GitHub CLI 2.108.0 against a local GraphQL
fixture. In each of the 36 cases per revision, the thread ended
its turn, woke once, read the pull request again and described
the result. No wait remained.

The [recipe](../../base/desktop/skills/crowbaros/github.md#watch-a-pull-request)
prints the finished checks, mergeability and pending checks separately.
The watcher stays asleep when a queued check starts. A review can
keep its ID when it is dismissed, so the watcher compares its state too.

The [Base tests](../../base/test_void_base.py) ran the filter on
synthetic pull requests and the shell block with a stand-in for
`gh`. On `b8f7aa1291`, both a new pending check and a temporary
unknown result for a conflict ended the watcher on the second
read. On `28d3dae497`, each watcher reached the fourth read.
One saw the pull request merge. The other saw the conflict clear.

To stop watching, end the saved wait with `end_wait` before
stopping the watcher. In a separate check, sending TERM to the
verified process group stopped a synthetic watcher and its child.
The four-client runs did not exercise manual cancellation.

The scripts chose the guide and the tool calls. The runs did not
test a live Model finding the guide or a live GitHub service. A
change that comes and goes between reads can still be missed.
