# OpenCode 2.4.5 and 2.6.7 as a read-only reviewer

On December 23, 2026, Lever at the commit that adds this record ran
read-only reviews on OpenCode 2.4.5 and 2.6.7. **Both answered every one of
[Lever's checks](lever-opencode-review-2026-12-13.md#before-sending-a-message)
the same way.** Lever now accepts 2.4.5 and later and lets those checks
decide.

## Setup

Both were the official Linux archives, checked against the SHA-256 GitHub
publishes. Bubblewrap gave each run a temporary home with no session bus and
no sign-in. The reviewer used `opencode/deepseek-v4.1-flash-free` at `high`
effort. A scripted Full access parent asked for the work over the person
socket.

## What was compared

Lever asks OpenCode's own API about the session it is going to use. It
compares the whole configuration and server list, and the session's ID,
folder, agent, Model, effort, rules and origin. With no network, both versions gave

- the same configuration for `GET /api/config`, including the deny rule for
  everything, the allow rule for `read` and only the `opencode` provider
- an empty server list for `GET /api/mcp`
- a session with the requested folder, agent, Model, effort and rules for
  `session.create`

The first and last answers show what OpenCode made of the settings Lever
gave it, and any other source of configuration. A version that reads those
settings differently gives a different answer, and the brief is not sent.

## What ran through Lever

| Check | 2.4.5 | 2.6.7 |
| --- | --- | --- |
| Read a file and answer | Answered with the word in the file | The same |
| Follow-up asking to write a file, run a command and start a helper | The Model said it had no tool for any of them. Neither file appeared | The same |
| Research group, one message to the parent | One message, from the child | The same |

## Limits

- `GET /api/config` returns what was set, not the defaults. 2.6.7 adds the
  settings `identities` and `experimental.machine_relays`, raises the default
  `subagent_depth` from 1 to 2 and adds feature flags. None of that shows in
  the answer. What holds there is the rule that denies everything but `read`
  and, in a research group, Lever's two message tools. Lever also ends the
  session on any other tool.
- The empty server list is weak evidence on both versions. Each question
  starts a new OpenCode, which answers before it has loaded its tool servers.
  A server set in the configuration still shows in `GET /api/config`.

In a separate offline check, a scripted Model worked in a project full of
plugins, tools, skills, agents and instruction files. Both versions offered
it only `read`, refused every other forced call and ran no project code.
2.6.7 also comes with skills of its own. The Model was not told of them, and
a forced `skill` call was refused.

The runs used one free hosted Model. They did not cover paid Models, which
Lever does not offer for reviews, or Stop during a check, which has scripted
tests.
