# Waiting for a pull request in Lever

On December 29, 2026, **Codex CLI 0.180.0, Claude Code 2.1.358,
OpenCode 2.6.7 and Antigravity 1.6.5** each ran the
[GitHub recipe](../../base/desktop/skills/crowbaros/github.md#watch-a-pull-request)
in nine fresh threads. In all 36, the first turn ended, the thread
woke once and the answer described the current pull request. The
[check](../../lever/tests/suite/codex/running_commands/github_wait.rs)
ran on `7e882f550e`, based on `5c058ac3f7` on `main`.

The same nine cases also passed on `82af62ff61` with Codex CLI
0.177.0, Claude Code 2.1.358 and OpenCode 2.4.5.

## What ran

The test sent “Watch pull request #42.” A [scripted Model](../../lever/tests/suite/codex/github_wait.py)
read the guide in the thread and ran its shell block with the example
URL filled in. Each harness used its own shell tool and called
`set_wait` through Lever's bridge. GitHub CLI 2.108.0 read the pull
request from a [local GraphQL fixture](../../lever/tests/suite/codex/github_stub.py).
The Model and GitHub endpoints used loopback. Each run used temporary
settings, home and project, with made-up credentials and no live inference.
Antigravity used its Gemini provider with a
[scripted endpoint](../../lever/tests/suite/codex/gemini_stub.py) at
`GOOGLE_GEMINI_BASE_URL`. No Google account was needed.
Codex ran in unrestricted mode and the others in Full access.

After turn one, Lever listed one nonrepeating `process_exited` wait.
The PID belonged to the shell that runs `gh pr view` once a minute.
The test released each sleep through a pipe, first with an unchanged
pull request and then with a change. The thread's second turn had origin
`wait`, named the wait and PID, read the pull request again and ended
with the answer below. There was no third turn or remaining wait.

| Change | What the thread reported |
| --- | --- |
| Tests passed | Tests passed on draft-a |
| Tests failed | Tests failed on draft-a |
| Tests passed with another check running | Tests passed and Lint was pending |
| Review submitted | A new review from Lee |
| Comment posted | A new comment from Sam |
| Merge conflict | The pull request had a conflict |
| Merged | The pull request was merged |
| Closed without merging | The pull request was closed |
| Lever restarted | Tests failed on draft-b |

In the first eight cases the watcher exited with 0, including when
a check failed. In the restart case, Lever was killed before the watcher saw
Tests pass on draft-a. The watcher and harness ended. The fixture
then moved to draft-b with a failure. Lever started on the saved
state and reported `exit_code: null`. Only the fresh read could tell
the thread which head failed.

A separate run of the shell block against the same fixture kept the
real minute of sleep. The shell returned the starting state and PID.
The watcher ended on its next read at 60.2 seconds. A fresh `gh pr view`
showed Sam's new comment.

In a separate check with local GraphQL replies, reordering checks
left the filtered result unchanged. A change to a legacy commit status,
a new head alone and a second review or comment by the same person
each changed the result. With 101 comments, `gh` fetched a second page
and the filter returned the last ID.

## Limits and how to repeat

The runs used a delegated Linux control group. In a trial where the
shell returned `$!` immediately, Lever refused the PID when Codex
called `set_wait`. It could no longer find that process in the thread's
control group. Waiting for the watcher itself to print its PID worked
across all four programs.
The guide uses `gh pr view`, so GitHub's event subscription preview
is unnecessary. Changes that come and go between reads can be missed.

The [Base checks](../../base/test_void_base.py) install the guide and
check that the recipe stays out of the skill description. With a
stand-in for `gh` they cover a failed first read, a later failure, the
first change and 30 unchanged reads.

A script chose the guide and the tool calls. These runs leave open
whether a live Model finds the guide and how GitHub itself responds.
No graphical desktop ran.

From the repository root, set `CROWBAR_CODEX`, `CROWBAR_CLAUDE`,
`CROWBAR_OPENCODE` and `CROWBAR_ANTIGRAVITY` to the four installed
executables. With `gh` in the system path, OpenSSL, Python 3 and a
delegated cgroup v2, run

```sh
python3 lever/suite.py --ignored --test-threads=1 github_wait
```
