# Reading a saved task answer in pages

On December 15, 2026 UTC, the [L43 checks](lever-issues.md#l43-read-the-rest-of-an-assigned-answer-on-demand)
used temporary SQLite stores, a fake harness and a scripted Codex
app-server. They exercised Lever and its [bridge](../../lever/README.md#reviews-through-the-crowbar-bridge).
No hosted Model or graphical guest ran. The checks establish what Lever
returns. They do not measure when a Model chooses to read more.

The [automatic return](../../lever/tests/in_process/service_in_process/review_returns.rs)
stopped at a character boundary and gave the next call’s arguments.
Failed and stopped tasks gave no continuation.
In the [in-process checks](../../lever/tests/in_process/service_in_process/bridge_reviews.rs),
two multibyte characters crossed successive cuts. The next pages began
at bytes 4,095 and 8,190. Joining all three excerpts reproduced the
answer exactly, including the final finding. Repeating the middle page
gave the same result. Every page marked the text as untrusted evidence.
The brief, a follow-up, a request and a tool log stayed out.

An exact 4,096-byte final page with embedded zeros ended the answer.
Lever refused an offset inside a character, an offset at the end and
invalid arguments. Reading made no harness calls, left the report held
and kept the child stopped. Stop on the parent during the folder check
prevented delivery of a pending page.

In the [socket checks](../../lever/tests/suite/codex/groups/handoff.rs),
two assignments in one child returned different findings after the
same prefix. The parent could read each finding after Lever restarted
and the parent moved to another harness instance. A handoff also let
the parent continue a finished answer while another child was working.
Only the finished answer had a continuation. Lever withheld evidence
from a helper, another parent and a session with insufficient access.
It refused reads when the folder identity changed and after the child
was archived or deleted.

## Repeat the checks

```sh
cargo test --locked --all-features -p crowbar-lever --lib only_task_result_accepts_a_page_offset
cargo test --locked --all-features -p crowbar-lever --test in_process -- task_result the_parent_gets_a_bounded_quoted_excerpt
cargo test --locked --all-features -p crowbar-lever --test suite -- task_result a_session_that_cannot_cover the_snapshot_uses_recent_progress
```
