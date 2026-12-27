# A second review in the same project copies

On December 27, 2026 UTC, three scripted Models reviewed a small change
and a one-line fix. On the second round, the median time for the whole
group was 551.298 ms in new copies before the change to Lever and
310.302 ms in the same copies afterwards. With the updated Lever and
new copies, the second round took 570.686 ms at the median.

## The two rounds

The [timing test](../../lever/tests/suite/codex/groups/copies/rounds.rs)
drives Lever through a scripted Codex app server and the parent's
`delegate` tool. Git and Cargo are real. No hosted Model or account took
part. The parent gives three children the same brief, each in its own
Git copy with a full commit ID and the same `compare_with`. It uses a new
key for the second round.

- Before, the parent asked three new children to check the fix in new
  copies. On `333baa9ee` with the timing test alone, Lever refused a
  request to give `continue_child` a workspace.
- After, on `34c786ba7`, the parent gave each returning reviewer's ID in
  `continue_child` and the fix in `workspace.start.revision`. The receipt
  had to name the same child and copy path. Each copy's `HEAD` had to
  name the fix.
- The control used the same updated Lever and asked three new children
  to check the fix in new copies.

In the test project, `book` calls a function in `counts`, a local Rust
dependency with 1,500 functions. The fix clamps a negative argument to zero
in `book`. The base was `ebf38c3a6a3f`, the change `a3a7f63c268f` and
the fix `747933724112`. Each reviewer ran
`cargo test --offline --locked --lib --message-format=json positive`
with its own ignored `target` and incremental compilation off.

All 90 focused checks passed. Cargo's `compiler-artifact` messages showed
both packages compiled on every first round and for all 30 fresh
second-round reviewers. For all 15 returning reviewers Cargo reported
`counts` as fresh and compiled only `book`.

## Elapsed time in milliseconds

The clock starts when the test sends the parent its tool call and stops
when it receives the whole group's report. That includes preparing the
copies, running the checks and delivering the answers. It leaves out
creating the project and committing the fix. Trials ran one at a time on
the same host, each with six cores. Reviewers within a group ran together.
The baseline ran first. On the updated Lever, each trial ran the returning
case and then the fresh control. The recorder wrote the samples after
each pair of rounds.

| Trial | Before, change | Before, fix | After, change | After, fix | Control, change | Control, fix |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 799.070 | 684.734 | 745.709 | 381.597 | 728.733 | 680.601 |
| 2 | 503.449 | 502.420 | 534.098 | 267.317 | 521.655 | 481.849 |
| 3 | 618.448 | 551.298 | 612.294 | 302.842 | 629.823 | 570.686 |
| 4 | 755.511 | 665.714 | 755.448 | 332.541 | 781.620 | 691.881 |
| 5 | 515.459 | 488.763 | 551.434 | 310.302 | 519.284 | 462.184 |
| Median | 618.448 | 551.298 | 612.294 | 310.302 | 629.823 | 570.686 |

The second-round median fell by 240.996 ms from the baseline.
First-round times varied even though those copies were always new.
These samples measure a small scripted workload. They give no estimate
for live review time or a full CrowbarOS build.

In separate five-trial runs during development, the two medians with
returning reviewers were 653.318 and 309.968 ms on `d094a7c09`, then
583.947 and 298.028 ms on `7944543fb`. With fresh copies on
`7944543fb` they were 570.092 and 539.696 ms.

To run both cases once from the repository root, build
[Lever's test examples](../../lever/README.md#build-and-test) and run

```sh
python3 base/capacity.py run -- cargo build --locked --all-features -p crowbar-lever --examples
python3 base/capacity.py run -- cargo test --locked --all-features -p crowbar-lever --test suite -- --ignored --nocapture --test-threads=1 two_rounds_in_
```

## What else was checked

In the [copy tests](../../lever/tests/suite/codex/groups/copies/review.rs),
the two commands below produced exactly the same patches as the
corresponding commits in the project.

- `git diff lever-previous lever-start` showed just the fixes.
- `git diff lever-base lever-start` showed the whole change.

A third revision advanced the first comparison and kept the original
base and exclusions. Unchanged source and ignored output kept their
file identities and modification times. A new independent reviewer had
one turn and a separate copy. Lever refused copies with local edits, staged
work, local commits, untracked files, a link or an ignored file in the way.
It gave reasons and offered a new copy. A clean copy could advance in the
same group as a refusal, even without an original comparison base.

The [service tests](../../lever/tests/in_process/service_in_process/thread_actions/work/copies.rs)
checked the approval text, declining and allowing the update, cancellation
and a failed task save followed by a retry. The [Git tests](../../lever/src/project/copies/tests/review.rs)
also checked an edit or commit during preparation and a `git status`
while the assignment was pending. On `7944543fb`, reading status before a
refusal left three paths staged. On `34c786ba7`, the same check found
no staged changes and the original index matched byte for byte.

Separately, all 39 [real Codex checks](../../lever/README.md#build-and-test)
passed on Codex 0.180.0 with a scripted Model on loopback. The timing
test used the scripted app server. These checks did not exercise a crash
during the update or the graphical drawer.
