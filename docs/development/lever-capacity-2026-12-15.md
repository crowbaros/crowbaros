# Checking capacity before delegation

On December 15, 2026 UTC, the [L46 checks](lever-issues.md#l46-show-available-capacity-before-delegation)
used temporary SQLite stores and scripted harnesses. They check what
Lever reports and enforces. How a live Model uses the count remains
untested. No guest ran.

The [scripted Codex parent](../../lever/tests/suite/codex/groups.rs)
had three places free while another parent worked in the same folder.
One research task left two places, even when the query named a different
harness. Two reviewers took the rest. Identical retries returned both
receipts at the limit. The existing client type read the same choices
as the person socket. Naming another parent in the query failed.

A group of three waited for confirmation in a separate run. The person
started one review in the meantime. On confirmation, Lever reported two
free places and refused the group. The store held one group, one task
and two threads. In another run, completing a review and making a
working sibling independent each freed one place.

The [in-process checks](../../lever/tests/in_process/service_in_process/bridge_reviews.rs)
put a running follow-up in one child and two queued messages in another
while Lever checked the folder. The reply counted two children. Making
the queue unreadable produced an error. Restoring it let discovery
succeed without starting another harness.

## Repeat the checks

```sh
python3 third_party/gpui/packaging/prepare-gpui.py &&
cargo build --locked --all-features -p crowbar-lever --examples &&
cargo test --locked --all-features -p crowbar-lever --test suite --test in_process review_targets_
```
