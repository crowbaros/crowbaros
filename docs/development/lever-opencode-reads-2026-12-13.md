# OpenCode reads across review turns

On December 13, 2026 UTC, Lever checked the [OpenCode review](lever-opencode-review-2026-12-13.md)
with the rule that every tool update must match a read already reported
on the current turn. The run used the official OpenCode 2.4.5 CLI and
`opencode/deepseek-v4.1-flash-free` at high effort without sign-in.

A temporary Lever store had a scripted Full access parent and an
OpenCode instance named by its program on the search path. A disposable
project contained two files with different words and an `opencode.json`
that allowed all tools. Project configuration was disabled for the
catalog probe and the review.

Through Lever's person socket, the parent requested a review that read
the first file. A follow-up on the same child requested the second file.
Each turn ended `done`, recorded one completed read and returned the
word from its file. Deleting the child returned `deleted` without a
warning. The child's private home existed before deletion and was gone
afterward.

This checks the read events from this CLI and Model. The [socket
tests](../../lever/tests/suite/codex/opencode.rs) exercise conflicting
helper metadata and updates with no matching read.
