# Base boots in CI on main alone

**Status:** accepted on December 4, 2026, by Jim Martin. It amends [ADR 0033](0033-crowbaros-is-public-and-base-boots-in-ci.md), which Jim Martin and Jason Alexander accepted: Base no longer boots on every pull request.

[ADR 0033](0033-crowbaros-is-public-and-base-boots-in-ci.md) put Base's boot check in CI on every pull request that changes what goes into the image, and on every push to `main`. Two weeks on, that check is the one every pull request waits for. These are the times GitHub recorded for CI's runs on December 4, 2026:

- **Pull requests took 10 to 32 minutes.** Every job but `Base boots` finished within about 7 minutes. `Base boots` took 16 to 32 minutes on a pull request, and about 16 on `main`, where the build it restores is its own.
- **About half the boot's build ran tests a second time.** `base/host/build.sh` ran `cargo test --release` for each project in the Void build root after building it. That compiled every project's tests in release mode, and on a pull request that changed GPUI's inputs it compiled GPUI again for some apps' tests. Each project's own CI job had already run the same tests.
- **The boot rarely caught what the other jobs missed.** Of the last 200 runs, 14 failed. In two of them `Base boots` was the job that failed: once on `main`, and once on a branch that was changing the boot job itself.

## Decision

- **A pull request does not boot Base.** It runs the quick jobs: the lab scripts, and each Rust project's format check, lint, and tests. `CI passed` waits on those alone.
- **`main` boots Base** after each merge that changes what goes into the image, and as each week starts, as before. A boot that fails on `main` is fixed before other work, as [AGENTS.md](../../AGENTS.md) already asks.
- **The boot's build only builds.** `base/host/build.sh` no longer runs each project's tests in the Void build root. CI runs them on every pull request, on Ubuntu.

## Considered options

- **Keep the boot on every pull request, without the second test run.** A warm boot would take about 8 to 10 minutes, still longer than every other job. Rejected: the boot so rarely fails on its own that waiting on it in every pull request costs more than the failures it catches first.
- **Boot pull requests that change `base/` alone.** Changes to the image's own packages, services, and boot checks are the likeliest to break a boot. Rejected for now: it keeps the slowest job on the changes that are slowest to build, and the rule for which paths boot is one more thing to keep right.

## Consequences

- A pull request's CI takes about as long as its slowest Rust job, about 5 minutes, and nothing on it boots a VM.
- A change that builds and passes its tests on Ubuntu but breaks Base's build or boot shows up on `main`, in the run after the merge. Whoever merged last fixes it with a pull request, as AGENTS.md says. A person who wants to see a boot before they push runs `base/void_base.py check`.
- Nothing runs a project's tests against Void's libraries or Void's Rust. A test that passes on Ubuntu and fails on Void goes unseen until it shows up in Base itself.
- Only `main` restores and saves the boot's caches, so no pull request depends on them.
