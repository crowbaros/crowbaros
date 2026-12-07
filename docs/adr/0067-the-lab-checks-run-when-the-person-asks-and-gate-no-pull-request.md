# The lab checks run when the person asks, and gate no pull request

**Status:** accepted on December 7, 2026, by Jim Martin. It replaces the gate in [ADR 0031](0031-the-compositor-is-built-in-this-repository-again.md), under which every pull request that changes how the compositor serves clients ran the Void guest check and attached its evidence log.

[`AGENTS.md`](../../AGENTS.md) asked for the lab checks CI cannot run before a pull request: `lab/void/compositor_check.py` for a change to how the compositor serves clients or to the check itself, and before and after captures, with a recording for motion, for a change to what an app shows. These run only on a machine with the graphical guest, take long, and held up pull requests whose tests and CI already pass.

## The decision

- **No pull request waits on a lab check or on captures.** The compositor check, the desktop check, and captures of an app run when the person an agent works for asks.
- **What a check that ran wrote goes in the pull request**, with the `main` commit it ran on.
- **CI is the gate**: `CI passed` on each pull request, and Base's boot on `main` after each merge, as before.

## Considered Options

- **Keep the gate for the compositor alone.** Rejected: the compositor check is the slowest of them, and the one that held up the most pull requests.

## Consequences

- A change to the compositor or to an app's look may merge with no evidence from the guest. Base's boot on `main` and labrat-1 are where such a change is first seen working.
