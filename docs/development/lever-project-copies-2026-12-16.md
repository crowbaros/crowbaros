# Preparing a project copy in Lever

These [project copy checks](../../lever/README.md#create-project-copy-project-copies-cancel-project-copy)
ran on December 16, 2026 UTC at `bbd5ef2f5bf9ed365ba15bf803dc4dfca26004eb`.
The project core was `a1e111db71f91823ab91eb91623730773527f5ae` on
`main` at `d311a105ea07f040fa60665df503babceaeddbce`. The tests used
temporary folders, local Git repositories and private test databases.
No hosted Model or guest ran. All project content was synthetic.

The 28 focused copy checks passed. The full run passed 1,439 Lever
tests and 112 protocol tests on repeat. An earlier run on this revision
had one failure. The existing harness shutdown test
`what_a_harness_writes_as_it_ends_is_read_and_thrown_away` saw
`Terminated` where it expected `Closed`. It passed in isolation and
in the full repeat with the same eight test threads. Formatting and
both Clippy checks passed.

## What reached the copy

The [socket checks](../../lever/tests/suite/projects/copies.rs) opened a
book and added an art folder. Selecting the second folder copied only
its files. A document edited in the copy survived a retry and a restart.
A database at version 27 kept the project ID through its first copy.
Seventeen copies came back in pages of 16 and one. Another project
could use neither the first project's copy ID nor its page cursor.

In a Git worktree, a file held one edit in the index and a second on
disk. The copy kept both, an untracked file and a deletion. The source
index bytes, branch list and status stayed the same. A linked worktree
kept its own edits and the source's worktree registrations stayed the
same. A new commit in the copy survived a retry.

Clean starts selected `HEAD`, a full commit ID, a local branch and the
locally recorded default branch of `origin`. Git read each independent
worktree, reported a clean status and passed `fsck`. The copy had one
commit. When exclusions removed tracked files, the source revision
and the copy's filtered base differed. The excluded blobs were absent
from the copy's object store. The setup file, checkout hook and filter
in the fixture left no execution marker. The source configuration and
refs stayed intact.

## What stopped or stayed behind

- The [service checks](../../lever/tests/in_process/service_in_process/copies.rs)
  refused an unknown or stale caller on both client sockets and refused
  the tool socket. The project list still answered with two copy workers
  occupied. A third request returned `working` without starting another
  copy. The harness spawn count stayed at zero.
- A second connection cancelled a pending request. A disconnect also
  stopped preparation. Both kept the original intact and saved no copy.
  Once recording succeeded, cancellation returned `refused`. Occupying
  the destination before publication preserved the other file, removed
  the unpublished record and let the same request key succeed on retry.
- The [filesystem checks](../../lever/src/project/copies/tests.rs)
  replaced a staging folder, changed a source during preparation,
  exceeded the size and depth limits and simulated a full disk at
  recording. A [byte-copy test](../../lever/src/project/copies/files.rs)
  stopped after one chunk on cancellation or a simulated full disk.
  A SQLite trigger rejected an insert. No real disk was filled.
- The fixtures exercised sensitive, generated, ignored and explicitly
  excluded files, nested Git metadata, submodules, links and a FIFO.
  A hard-linked ignore file stopped preparation. Unresolved conflicts,
  a locked index, redirected Git metadata and a conflicting branch
  never caused a fallback to the original.
- Moving or replacing the source or working folder kept the saved
  entry visible with the corresponding availability flag cleared.
  A retry recreated neither folder.

## Limits of the check

The Git tests cover local SHA-1 objects, including packs. They did
not fetch a remote. Exclusions use names and local rules and cannot
identify every secret. A walk cannot freeze unrelated concurrent
edits. The time limit is cooperative and cannot interrupt blocked
kernel I/O. Abrupt process death between recording and publication
can leave private staging data or an unavailable record. No test
cut power or measured disk durability.

The [drawer and launch checks](lever-project-issues.md#5-concurrent-work)
belong to later work. These checks exercised no assignment, integration,
discard or cleanup of a published copy.

## Repeat the checks

Use Rust 1.100.1 and Git. From the repository root, run

```sh
export RUST_TEST_THREADS=8 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cargo build --locked --all-features -p crowbar-lever --examples
cargo test --locked --all-features -p crowbar-lever --lib --test suite --test in_process -- project::copies projects::copies service_in_process::copies
cargo test --no-fail-fast --locked --all-features -p crowbar-lever -p crowbar-protocol
```
