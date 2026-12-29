# What CI compiles for Lever's tests

On December 29, 2026 I counted what Cargo builds for Lever in CI and in the
daily [harness check](lever-harness-releases.md). The daily check now builds
fewer programs. CI's Lever jobs still each build their own.

## CI's five jobs

Three `Lever` jobs and two `Codex` jobs run on separate machines. I read the
logs of 108 successful CI runs from December 26 to 29. In a `Lever` job,
building is the time from the start of the step until the script prints its
share of the tests. In a `Codex` job it is the time Cargo reports. Times are
medians in seconds.

| Jobs | Runs | Build, each `Lever` | Build, each `Codex` | Build, all five | Restore, all five | Tests, all five | Runner time, all five |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Cache restored, sources changed | 96 | 106 | 67 | 452 | 114 | 2,130 | 2,875 |
| No cache restored | 10 | 172 | 126 | 802 | 5 | 2,308 | 3,258 |
| Cache restored, Lever unchanged | 2 | 2 | 0.2 | 8 | 114 | 2,211 | 2,489 |

With a cache, a `Codex` job usually compiled three crates: `crowbar-protocol`,
`crowbar-lever` and `crowbar-agent`. Without one it compiled about 203. The
`Lever` jobs do not print what they compile. `Lint` builds the same test
programs when it prepares the cache on `main`. In 300 successful runs that step
ran in 26 of 90 pushes and took a median of 270 s for all Rust crates.

So what repeats is mostly Lever itself. Building takes about 16% of the five
jobs' time. The cache cannot remove it, since the sources differ from the cached ones.

## One build for all five jobs

I estimated this and did not build it. The 12 programs Cargo reports are
758 MB, or 151 MB with `zstd -3`. Compressing took 1.6 s and unpacking 0.6 s
on four local processors. I assumed 8 s to pack and upload, 4 s to download and
unpack, 10 s to start a machine and check out the sources, and 2 s in the queue.

- Runner time falls by about 300 s of 2,875 s in a typical run. It falls by
  about 400 s if the test jobs also skip restoring the cache, and by about 440 s
  if they skip installing Rust too. One `Lever` job runs the documentation
  tests, which need Cargo, so not every job could.
- The slowest `Lever` job ends about 15 s later, the median over the 96 runs,
  because every job waits for the build and a second start. In most pull
  requests a `Lever` job is the last that `CI passed` waits for. The estimate
  leaves out a busy queue, where one `Lever` job waited 12 minutes.

It fails the condition that `CI passed` comes no later, so the jobs keep their
own builds. A fourth `Lever` job would cost little once the build is shared and
could win the time back. That needs a trial on GitHub's runners.

Giving each job whole test programs would also avoid some building. On
December 29 the library's tests took about 570 s a run, `suite` 630 s and
`in_process` 440 s, so even shares need fixed weights that drift as tests are
added. The slowest job already spends 73 s more on tests than the average one.
I left the shares as they are.

## The daily harness check

It ran `cargo test --no-run`, which builds every test program, and then ran only
`suite`. Over five days its 15 jobs that build took 69 to 154 s to compile six
crates each, with a median of 101 s.

These builds ran on four processors of a busy machine with Rust 1.101.0, the
settings of CI and dependencies already built, after touching
`lever/src/lib.rs`. Units are what Cargo reported, and memory is the largest
single process.

| Build | Units | Built again | Programs | CPU (s) | Elapsed (s) | Memory (MB) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Every test program, before | 257 | 13 | 12 | 363 | 178 | 4,268 |
| `suite` and the examples, after | 252 | 8 | 7 | 148 | 97 | 2,765 |
| `suite` alone | 248 | 4 | 3 | 128 | 89 | 2,803 |
| The library's tests | 246 | 2 | 1 | 196 | 130 | 4,201 |
| `in_process` alone | 248 | 4 | 3 | 116 | 82 | 2,789 |

The five programs no longer built are the unit tests of the library and of the
two programs, `in_process` and `terminal_client`. All 252 units have the same
paths as in the full build, so the cache CI saves still serves them and `suite`
is the same program with the same tests. `suite` alone leaves out the four
examples that its tests start.

From an empty target directory the new build compiled its 252 units in 133 s
with 408 s of CPU time. The old one compiled 257 with about 676 s of CPU time.
The two had different shares of the machine, so only the CPU time compares, and
roughly.

With that build, the checks of Codex 0.180.0 and OpenCode 2.7.0 ran in
Bubblewrap with no network or account. All 45 Codex tests and all 17 OpenCode
tests passed on the first try. That day's run on GitHub, with the old build,
ran the same number. The OpenCode comparison reported one new
plugin, `opencode.tool.handoff`, as the run on GitHub also did.

## Not measured

- The new daily build on GitHub's runners.
- A shared build on GitHub's runners, its real transfer times, or a fourth
  `Lever` job.
- Total memory of all processes together.
- The Claude Code check with the new build.
