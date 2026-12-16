# Project copies from local Git repositories

This December 16, 2026 UTC check repeats the [project copy walkthrough](lever-project-copies-2026-12-16.md)
at `2af0a4774685b397508becaa1bf80dd44d33d2ce` on the project core from
`main` at `2910dbfab679e1a279169e5438888d7800332513`. Use these revisions
to repeat the checks on the branch submitted for review. All work used
temporary folders, local Git repositories and private test databases.

## Current work and clean starts

The [socket tests](../../lever/tests/suite/projects/copies.rs) exercised
both loose and packed Git objects shared by a local clone. Starting with
current work or `HEAD` produced a clean copy at the expected revision
with its own object store. A source branch named `lever` left the default
copy branch available. The same branch names worked before and after
packing the refs.

After replacing a submodule with ordinary files, the copy kept the staged
content and the later edit. An ignored file replacing a tracked directory
stayed out. Both `.gitignore` and `.git/info/exclude` applied their first
rule after a UTF-8 byte order mark. A symbolic link in place of ignore
rules stopped preparation and left no copy.

The [service tests](../../lever/tests/in_process/service_in_process/copies.rs)
retried a completed key while another copy was in progress. Lever returned
the first copy and listed only the published work. Retrying the pending
key reported `working`. Both copies appeared when the second one finished.
No harness started.

## Results and limits

The [repeat commands](lever-project-copies-2026-12-16.md#repeat-the-checks)
select 34 copy tests. All passed. Across Lever, the protocol, the terminal
client, the shell and Lever Settings, 3,029 Rust tests passed. Three
desktop peers were ignored. The harness shutdown test ran separately
under an isolated user ID. Formatting, both Clippy checks, guardrails,
158 xtask tests, 214 lab tests, Python lint and 90 workflow tests passed.

These checks used local SHA-1 repositories. A clean start writes Git
blobs without checkout filters or working tree encoding conversions.
No test cut power or measured crash durability. The tests used no guest,
remote fetch or live Model. Choosing a copy in the drawer and starting
work there belong to the [concurrent work checks](lever-project-issues.md#5-concurrent-work).
