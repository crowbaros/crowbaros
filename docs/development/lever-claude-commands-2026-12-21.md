# Delegated reviews with offline commands

On December 21, 2026 UTC, an installed **Claude Code 2.1.353** reviewer
read three different changes in a disposable Git repository, ran a test
and wrote private temporary output. The original folder and index stayed
unchanged. With scripted replies, the same CLI also completed a
file-only review.

The implementation under test was `38ee922d`, based on `724eda77` on
`main`. The signed-in check ran during development, before the final
selection and focus changes. The [review tools](../../lever/README.md#review-tools)
describe what each assignment can use. These checks cover
[L51](lever-issues.md#l51-explain-a-failed-assignment),
[L52](lever-issues.md#l52-run-commands-in-a-claude-code-review) and
[L53](lever-issues.md#l53-choose-a-target-by-verified-access).

## Signed-in review

A temporary Lever store used a stub parent in Full access. The person
socket requested `commands-with-scratch` with `sonnet` at high effort.
The child ran with `read-only+never`. Only Claude Code contacted the
hosted Model. The child reported these changes in the fixture.

| Input | Result |
| --- | --- |
| `git show HEAD` | `first` became `committed` |
| `git diff --cached` | `committed` became `staged` |
| `git diff` | `staged` became `evergreen` |
| `rg evergreen` | Matches in the ledger and the test |
| `python3 verify.py` | The test passed |
| Write and read under `$TMPDIR` | The reviewer read back `proof` |

The review finished in 5.456 seconds. A follow-up in the same session
recalled `evergreen` in 1.202 seconds. Neither turn needed a tool
approval. A comparison before the review, after it and after the
follow-up found the same paths, modes, modification times and file
digests throughout the repository, including hidden files and the Git
index. This was one live example with synthetic data.

## Scripted provider and isolation

A separate network namespace contained a loopback provider with scripted
replies. The installed CLI used a disposable account. These runs
exercised real tools without hosted inference.

| Check | Observation |
| --- | --- |
| Git, search, test and temporary output | All succeeded. A follow-up had fresh scratch space. |
| Project, hidden file, Git index and a file above the project | Writes failed. The original contents remained intact. |
| Command networking | A connection to the loopback provider failed while the CLI could still reach it. |
| Private state | The account marker, dummy provider key and test variable were absent from the command’s view. The Read tool refused a file outside the folder. |
| Additional tools | The CLI reported Write and Agent disabled. A request to run outside isolation produced no result and left no marker. |
| File-only assignment | Read returned `evergreen`. Bash was unavailable. |
| Missing ripgrep | Discovery offered files only. Lever refused a command requirement before dispatch. |
| Bubblewrap failed to start | The task reported that command isolation could not be verified and suggested checking the harness and sandbox tools. |

Neither fault sent a brief to the provider. The CLI itself is trusted.
It can contact its provider, share project contents with the Model and
save sessions in the account directory. A command has separate limits.
The [launch checks](../architecture.md#delegation-between-threads)
require Linux user namespaces, Bubblewrap, socat and ripgrep. Builds
that write into the original folder need a different output directory.
A linked worktree’s Git metadata outside the folder may be unavailable.

## Failure reports and reviewer choice

The [service checks](../../lever/tests/in_process/service_in_process/bridge_reviews.rs)
and [return checks](../../lever/tests/in_process/service_in_process/review_returns.rs)
exercised failed setup, rejected session checks, interruption, an
unexpected exit and an unknown failure. The task event, history, return
and `task_result` kept the explanation tied to the assigned turn.
Unrecognized errors, paths and partial answers stayed out of the report.
Stop and refusal remained distinct. Tests covered follow-ups, restart,
promotion, deletion and a successful sibling.

The adapter and socket tests covered Codex, Claude Code, OpenCode and
Antigravity. They checked discovery, requirements, admission, continued
access and changed settings. A file-only child stayed file-only on reuse.
An incompatible member could be refused while an eligible sibling ran.
The [Claude Code checks](../../lever/tests/suite/claude_code.rs) withheld
messages when live settings or sandbox reports disagreed. The other
adapters used fixtures in this run. Catalogs supplied no per-task price.
OpenCode’s verified free hosted choices carried that restriction.

## Drawer and terminal

The [review gallery](../../lab/void/README.md#review-delegated-work)
drove the shell with simulated keystrokes and fixed thread records.
All 96 captures were inspected in order. Each theme covered a 360 px
drawer with default and large text, a 760 px split view and a 1024 px
window with large text.

- Shift+Tab twice outlined the failed task and its explanation. Enter
  exposed the partial answer in the child. Escape restored the outline
  on the same row. Tab twice put “Check this first” in the parent draft.
  The successful sibling still offered its result.
- Expanded evidence showed the assigned access. Long titles shortened
  with an ellipsis. The reason wrapped below the row. The access labels
  and keyboard hint fit at the narrowest width with large text.
- In `@`, Down twice moved from file references to the command reviewer
  and then the file-only reviewer. Up and Enter selected the command
  reviewer. Typing “before merging” kept the selection. The empty list
  explained that no reviewer was available and kept file references.
- Terminal tests checked `reviewers`, capacity, `--tools`, task status
  and failure text. The gallery used no live desktop session or provider.

## Timing and Stop

Each series used seven runs with a fresh Lever store and repository in
each run. The installed CLI received scripted replies without tool calls
for the launch measurements. The ordinary turn ran first, followed by
one review, then another ordinary turn and review started together.
Ordinary time covers send to completion. Review time covers the request
through the final task event. The concurrent measurement ends when both
finish. The baseline used `724eda77` and ran again after both
configurations of `38ee922d`.

All times are in milliseconds. The change compares each median with the
first baseline series. Hosted inference and network latency are excluded.

| Configuration | Measurement | First | Median | Change | Range |
| --- | --- | ---: | ---: | ---: | ---: |
| Baseline | Ordinary | 117.78 | 98.24 | — | 96.39–117.78 |
| Baseline | Review | 85.21 | 83.77 | — | 82.17–85.22 |
| Baseline | Both together | 122.27 | 122.27 | — | 109.11–128.93 |
| File-only | Ordinary | 109.74 | 101.10 | +2.86 | 99.36–109.74 |
| File-only | Review | 85.06 | 84.37 | +0.60 | 82.71–85.49 |
| File-only | Both together | 118.10 | 118.78 | -3.49 | 113.30–125.52 |
| Commands and scratch space | Ordinary | 101.67 | 101.67 | +3.43 | 97.23–111.72 |
| Commands and scratch space | Review | 251.52 | 247.14 | +163.37 | 244.85–251.52 |
| Commands and scratch space | Both together | 252.30 | 252.30 | +130.03 | 155.43–257.69 |
| Commands and scratch space | Stop reply | 1.89 | 1.50 | — | 1.42–1.89 |
| Commands and scratch space | Stopped task | 32.57 | 32.57 | — | 30.71–41.67 |
| Commands and scratch space | Command gone | 32.59 | 32.59 | — | 30.73–41.71 |
| Baseline repeat | Ordinary | 102.46 | 100.90 | +2.66 | 99.77–104.64 |
| Baseline repeat | Review | 86.14 | 84.79 | +1.02 | 83.42–86.14 |
| Baseline repeat | Both together | 118.53 | 118.53 | -3.74 | 112.99–125.91 |

The file-only review median was 0.60 ms above the baseline. Repeating
the baseline gave a 1.02 ms difference. Enabling command isolation added
163.37 ms to the median review in this workload. The ordinary turn
medians all fell within the first baseline range. The concurrent command
runs varied more, with one pair finishing in 155.43 ms. These short
local trials do not predict response time from a hosted Model.

In each command run a separate assignment wrote a scratch marker and
started a 29-second sleep. After observing both, the client sent Stop.
The last three command measurements start at that request and end at
the reply, the stopped task event and the observed exit of the sleeper.
All seven runs released the place, taking available capacity from two
back to three. No marker remained on the host. The ordinary thread
completed another turn. Each service exited cleanly.

## Automated checks

The four tested Rust packages passed 4,967 tests, including three
opt-in Claude Code isolation tests. Four unrelated shell checks stayed
ignored by default. Tests ran in an isolated environment with a private
runtime and no installed skills. An installed Theme Studio launcher
entry duplicated a fixture’s accessibility ID. The same launcher test
passed with that entry hidden.

The checks also passed 161 workspace guardrail tests, 894 Python tests
and all 20 Kani harnesses for `crowbar-protocol`. Clippy covered test and
shipping targets. Formatting, dependency checks and the Python and shell
linters passed. The dependency check warned about a missing license field
in the existing `tree-sitter-graphql` manifest.

To repeat the Rust checks, build the Lever and terminal binaries and
examples, then run the package tests. The last command requires the
Linux isolation tools.

```sh
cargo build --locked --all-features -p crowbar-lever -p crowbar-agent --bins --examples
cargo test --locked --all-features -p crowbar-protocol -p crowbar-lever -p crowbar-agent -p crowbaros-shell
cargo test --locked --all-features -p crowbar-lever --test suite claude_review_command_isolation -- --ignored
```
