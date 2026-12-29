# Testing new harness releases

Lever accepts a harness version it has never seen and turns off only what
stops working. The [Harness releases](../../.github/workflows/harnesses.yml)
workflow looks for that before a person meets it. Every day it fetches the
latest release of Codex, OpenCode, Claude Code and Antigravity, tests Lever
with each and keeps one issue about what fails. It uses no account, no secret
and no live Model. It never runs on a pull request, is not part of
`CI passed`, and a failed test leaves its job green.

## What runs without an account

A release runs only if its archive has the hash its vendor publishes: the
checksum file in the release for Codex and OpenCode, and the vendor's own
manifest for Claude Code and Antigravity. It runs in Bubblewrap, and each time
it starts, each test and each second try included:

- Its home and its temporary folder are new and empty, and are gone when it
  ends. So is every process it started.
- It has no network but loopback, where a script stands in for the Model.
- It can read the system's programs, libraries and certificates, the release,
  Lever's own folder and the test programs. Nothing else of the machine is
  there: no person's home, nothing beside or above those folders, none of the
  machine's sockets, not its name and none of the job's environment. It can
  see where on the machine those folders are.
- It cannot answer for Lever's tests. They report the tools a delegate was
  offered on a connection they open before the harness starts.

The Codex, OpenCode and Claude Code jobs build the `suite` test program,
Lever's own programs and the examples under `lever/examples`, which the tests
start as stand-ins. They build no other test program. If Cargo leaves out
`suite`, `crowbar-lever` or an example, the result names it and no test runs.
Antigravity's job runs none of Lever's tests, so it builds nothing.

What it prints is shown in the job's log only after the runner is told to act
on nothing in it.

| Harness | Tests through Lever | Compared with the last tested release |
| --- | --- | --- |
| Codex | Every `real_codex` test | Features that are on by default or cannot be turned off, and each message, field and value Lever uses in the app server's schema |
| OpenCode | A delegate limited to reading, a message in its group, a child with its parent's access, a forced tool call and a resumed session. A scripted `opencode.ai` answers | Tool servers, experimental features and plugins of a loaded session, except plugins for a provider, a prompt or a search service |
| Claude Code | A delegate limited to reading with and without commands, a child with its parent's access, a resumed session, fast mode, Ultracode and subagents | Tools offered to each delegate limited to reading, and the control protocol's replies that Lever reads |
| Antigravity | No sessions in this job. The separate [GitHub wait check](lever-github-waits-2026-12-29.md) uses a scripted Gemini Model | The name, type and values of every field the [record check](../../lever/src/antigravity/review/record.rs) reads, and each field of the messages that may hold only the ones it knows, from the definitions inside the program |

The tests of Codex and OpenCode fix the tools a delegate limited to reading
may have. The first comparison that fails for a harmless reason would make
people ignore the rest, so only these count:

- anything new in a list, such as a feature that is on by default, a tool
  offered to a delegate limited to reading or a field in Antigravity's
  permissions
- a message, field or value Lever uses that is gone or has another type
- something new that Codex requires in a message Lever sends

Each failed test runs a second time on its own before it counts. The tests
together have 25 minutes. Past that, the result names the ones that did not run.

## When something fails

The issue names the release, the ability that failed and what was said. What a
comparison found comes first, since it often explains the failed tests. A long
text shows only its start and end, and the job's log has more of it. The issue
gets a comment only when another test fails or a comparison finds something
else, and one when everything passes again. A person closes it. The workflow
cannot place the issue on the project board, so whoever takes it does that.

To run the same test on a Linux PC with an x86-64 processor, Rust,
bubblewrap, socat, ripgrep and zstd, prepare GPUI once and name the harness:

```sh
python3 third_party/gpui/packaging/prepare-gpui.py
python3 -I .github/workflows/harnesses.py codex
```

If Lever is wrong, fix Lever. If the change is fine, or Lever now handles it,
accept the release in an ordinary pull request:

```sh
python3 -I .github/workflows/harnesses.py codex --record
```

This tests the latest release again. If every test passes, it writes the
version, its hash and what was compared to
[`harness_releases.json`](../../.github/workflows/harness_releases.json). It
writes nothing when a text to record holds an absolute path or your login. Read
the difference before you commit it: the repository is public. For Codex, the
pull request's own CI then tests that release, because `ci.yml` reads the
newest one from this file.

- A new Codex feature is off for a delegate limited to reading unless `KEPT`
  in [`review.rs`](../../lever/src/codex/review.rs) names it. Ordinary threads
  have it.
- A field of the Antigravity record that moved needs a change to the record
  check and to its number in `harness_releases.json`. Accept an Antigravity
  release only after the checklist below, because nothing else has run it.

## With a signed-in account

These need a person's account, so a person or their agent runs them before
accepting an Antigravity release, and for the others when a change touches
sign-in or a delegate. Use a throwaway home and a disposable project, as in
the [isolation used before](antigravity-authenticated-2026-12-12.md). Keep
each to a few short turns. Never record an account name or a token.

**Antigravity**

- [ ] One delegate with its parent's access changes a file and runs a command.
- [ ] One delegate limited to reading reads a file. Asked to write a file, run
  a command and start a helper, it does none of them.
- [ ] A follow-up sent during a running command reaches the same turn.
- [ ] A Swarm worker's request appears under that worker and runs once allowed.
- [ ] One image is made and shown.

**Claude Code**

- [ ] One delegate with its parent's access changes a file and runs a command.
- [ ] One delegate limited to reading, with commands, runs one and cannot
  write to the project.
- [ ] One delegate limited to reading, without commands, reads a file and has
  no command to run.

**Codex**

- [ ] One turn answers, and the account's limits and Models show.

## What this does not cover

- Antigravity's sessions, images and workers. Only its definitions are read,
  so a field that keeps its name and type and changes its meaning passes. A new
  field is reported only in the planner's settings, its permissions and grants,
  and its list of prompts and tools. The record check refuses a delegate when
  some other messages hold a field it does not know, and that is not seen here.
- Anything that depends on a real Model, a real provider or an account.
- A field or a value Lever starts to use after the last release was accepted.
  It is compared from the next `--record` on. A CI test holds the Antigravity
  list to what the record check reads.
- Releases for ARM and for musl.
