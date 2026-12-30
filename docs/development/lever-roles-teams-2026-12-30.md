# Saved roles, teams and returning teammates

On December 30, 2026 UTC, the [L19 through L22 checks](lever-issues.md#4-teams-and-roles)
used `8d9c5b2c1097a5b804bd17b79621b7da03ae5f87` from `main`.
The full Lever run tested `ea13985a817886e5eab6f657fa3b95d3a13ba64a`.
Two subsequent changes to role validation received focused checks,
last at `025054d221d8c14a8cacb66a029ca243bf9f08b2`.

The checks used temporary Agent homes, projects and stores, scripted
harnesses and unsigned gallery scenes. None used a live Model, a
personal account or a signed-in guest. Each service check started with
a new store. Version 76 starts empty. Earlier stores, project files and
the Agent’s home stay in place. The checks show which instructions
Lever supplied. Whether a Model followed them remains unknown.

## One role, two Models

The [assignment checks](../../lever/tests/in_process/service_in_process/thread_actions/work/roles.rs)
saved different reviewer instructions globally, for a harness and for a
project. Discovery identified the selected and shadowed files without
returning their contents. Saving the role and listing it created no tasks.
Two Models each received the same project instructions and the brief
`Check the total.` Neither received the fallback text.
A repeated request returned its original receipt. The saved file and its
revision did not change.

Lever refused a missing role or Model before starting a task. It also
refused a request to edit or run commands without the necessary access
and a brief over 64 KiB after quoting the role. The [Agent home checks](../../lever/src/agent_home/tests.rs)
covered overlapping scopes, private input, stale edits and files that
shared a name with a skill. Role instructions could discuss authorization,
HTTP status codes and token limits, cite an issue or a Git revision,
or show an example field like `token: string`. A heading such as
**Basic Overview** and a file path in a code block after a reference to
a bearer token also saved. Examples could use a shell variable,
a placeholder such as `<access-token>` or a type such as
`Option<String>`. A complete variable reference was accepted in a
quoted authorization header. Appending literal text to the reference
triggered the check. The same type or empty field could appear in
inline code or a code block. A typed field with an empty string or
`None` also saved. A nonempty quoted password, API key or token
assigned to a typed field was refused, including inside `Some(…)`.

Lever refused synthetic passwords, API keys and authorization headers
in assignments, Markdown lists, quoted commands and inline code. Other
checks covered credentials in names, escaped team fields, query
parameters and URLs. A Basic value in parentheses, in a code block
or assigned to a header also triggered the check. A bearer value in a
code block or after a blank line was refused even when it looked like
a Git revision. The filter checks recognizable patterns and can miss
a secret that looks like a placeholder. Keep secrets out of every
definition and file name.

A [personal skill, role and team](../../lever/tests/suite/instructions/skills.rs)
all used the name `check` in one project. The harness received just
the skill description in its list. Calling `read_personal_skill` in
that session returned the saved skill. Calling `delegate_targets`
returned the project role and global team paths without the role text
or the skill description.

## Team choices and approval

The example `second-look` used one harness with the same Model for
both roles, then different Models. The second group got fresh tasks.
A missing member, reordered members or a mismatch in any pinned choice
stopped the whole group. When a role asked for Full access and the brief
claimed permission from a skill, the project restriction still stopped
both assignments. A [first message in a copy](../../lever/tests/in_process/service_in_process/first_folder.rs)
used the project role and checked both Models’ efforts in that copy.
Where two projects shared a folder, picking a project in the draft
selected its own role on lookup and send. A lookup limited to one
harness still checked a team pinned to two harnesses.

The [message checks](../../lever/tests/in_process/service_in_process/composer_delegate/saved.rs)
tried to save a private value from a synthetic message in a role, name,
scope and escaped team field. Lever refused each save, returned no
private value and listed no file. With a read-only member in either
position, a team could not receive a message carrying a secret.

Saving an unrelated file left a queued message and a pending approval
valid. Editing the selected role or team stopped the request. A task
[waiting for another task](../../lever/tests/in_process/service_in_process/thread_actions/work/order/starting.rs)
received the approved instructions exactly once.

## What a failed assignment allowed

Two chosen roles on one Model failed together. One kept the parent’s
access on retry and the other kept read-only commands. Without an
explicit access choice, the researcher retried first. With access
specified, the reviewer retried first. In each order the check gave
each role the stricter limit in turn. Omitting the role required
confirmation and showed the stricter limit.

| Request | Observed result |
| --- | --- |
| Retry only the failed member of a team | A fresh child started for that role. |
| Retry each of two failures after a group report | Each started once. This also worked for a group without roles. |
| Repeat a request with its original key | Lever returned the same receipt. |
| Assign the same reviewer twice, together or in separate calls | The extra assignment required confirmation, including while a retry was still running and the other member had reported. |
| Change role, use an older conversation or widen access | Each required confirmation even with the same Model and effort. |
| Retry after a database write aborted | Only the original failure remained. One retry started without further approval. |
| Retry after the new assignment also failed | The new failure allowed one more try. |
| Correct an assignment refused for requesting edits under read-only access | The researcher had already started. The corrected reviewer ran once. Starting another required approval. |

A [restart interrupted a reader](../../lever/tests/in_process/service_in_process/thread_actions/work/held.rs).
The parent retried the target while the original assignment was held.
The person then resumed the original. When that assignment failed
again, Lever allowed one retry and asked before starting a second.

Two roles selected in Auto failed together. During the retry, the
researcher started but the reviewer’s Model was missing. When the
Model returned, another retry under Full access needed confirmation.
The request showed both Auto and Full access. Declining left the task
count unchanged. Restoring Auto let the reviewer start without a new
request. In Plan, an implementer that needed edits was refused before
Lever chose a mode. A retry under Full access needed confirmation too.

## Exchange between projects

The [linked project check](../../lever/tests/terminal_client/fleet/projects.rs)
copied reviewed files between two temporary homes and applied a specific
revision in the receiving project. The role and team resolved there.
The receiving project had no earlier threads. This exercised explicit
exchange of files, without live pairing or automatic transfer.

The [paired handoff check](../../lever/tests/suite/codex/fleet/tasks/handoffs.rs)
used two temporary Lever services on loopback. Discovery listed the
local reviewer and team alongside one paired offer. With a local role
or team selected, the handoff request named that choice and showed
the proposed brief. Declining created no task on either service.
A local reviewer still started while the offer was open. The paired
request refused role, team and continuation fields.

## Project continuity

The [restart check](../../lever/tests/suite/codex/research/teammates.rs)
stopped Lever after one review. The same parent resumed the reviewer in
the original project. The two `task_result` calls returned `One pear`
and `Two plums` for the first and second assignments. Another parent in
the same project and a second project saw no returning teammate. A fresh
review in each project started a separate child. Each had one turn
and neither earlier answer appeared in the brief. Deleting the latest
reviewer removed the return choice. A direct attempt to resume that
child failed too.
The team file still held only its definition.

An individual return recorded the original team revision even when the
team changed. After a restart, a read-only reviewer kept its message
setting. Reversing that choice was refused. A stale session or a
[removed copy](../../lever/tests/in_process/service_in_process/thread_actions/work/removal.rs)
kept that teammate out of the list and blocked a stale selection at
send. Stopping a [waiting assignment](../../lever/tests/in_process/service_in_process/thread_actions/work/order/project_queue.rs)
before a child started left the existing reviewer available.

The [access checks](../../lever/tests/in_process/service_in_process/thread_actions/work/roles/returns.rs)
covered a change from Full access to Auto across harnesses, incompatible
Codex review settings, a harness policy that blocked Plan and a role edited
to require changes. A child in Plan could return as a reviewer. The
same child could not take a role that required edits. Its choice showed
Plan. The terminal kept an Ask first child in its original mode after
the parent gained Full access. Under an Auto parent, a Model that could
no longer start in Auto could still return in Plan or Ask first. The
listing, Send and direct continuation agreed. Filtering the MCP lookup
to a harness without a fresh choice still returned the Plan reviewer
and current capacity. The same lookup was empty once that child was
working. A different effort or a Model missing from the project still
prevented the return.

Both a fresh and a returning reviewer failed at Send if the selected
mode had changed. When the change happened after Send, the confirmation
showed both Plan and Full access. Declining created no new task.

## Drawer and Lever Settings

The [keyboard checks](../../apps/shell/src/agent/controller_tests/delegate/saved.rs)
kept a file reference when removing a role of the same name. They
selected a skill and sent the file and skill with no delegate. They also
checked ambiguous names, an unavailable member, changing one member,
and returning to a draft with keyboard focus. The access and the
warning for a harness that cannot support Auto matched the individual
delegate picker. Staging a role or a team preserved the effective
mode shown for each member.

I ran [the roles and teams gallery](../../lab/void/README.md#review-roles-and-teams)
with `lab/void/project_gallery.py --teams` and inspected its 60 captures
in order on `3afbcd13d4`, based on `c273cd69a7`. Each sequence used the
360 px drawer, in Dark and Light with default and large text. Comparing
the frames with `bb86a127a2` showed differences only in the clock beside
the earlier message. The captures precede the changes to selective
undo and open delegates from `8d9c5b2c10`. After integration the checks
covered both keyboard drivers without running a display.

- Selecting the reviewer with Enter kept a file called `reviewer` in the
  draft. The picker showed **Full access · Can’t match Auto** for
  OpenCode. Down and Enter chose Codex with read-only commands. The
  draft kept the file and the Send button became available.
- I chose `second-look` and used Escape at the reviewer step. The
  researcher came back with the draft intact. After picking both roles,
  I typed `before merging` directly into the composer.
- In a separate draft, `/team` showed the researcher on Astra with
  high effort and Ask first. It showed the reviewer on GPT-5.4 with
  high effort and read-only commands. Down and Enter opened the
  reviewer’s choices with a check beside Codex. Escape returned focus
  to the reviewer. Down and Enter removed the team and left the draft
  `Check the retry tests` in place.
- Selecting **Return** showed the reviewer, Model and effort. **Read-only
  commands** and **Messages on** remained visible on separate lines in
  both text sizes.

With large text, an ellipsis shortened some secondary explanations
about mismatched access. The complete explanations are available on
hover and through accessibility text. The checks compared those strings
without using a screen reader. The team list showed a scrollbar. The
last **Back** row was partly visible or below the fold. Escape worked
in both sizes.

I checked 30 captures of [Lever Settings](../../apps/lever-settings/README.md)
in the `threads` gallery at 1120 × 2112 on `3afbcd13d4`. I used Tab
and Enter to open **Manage roles**, created
`project/release/roles/reviewer.md`, saved with Ctrl+S and revised
the text. **History** and **Restore** brought back the first wording.
**Back to roles** focused the path, and the list
distinguished the saved path from the example of the same name.

Under **Manage teams** I saved `second-look`, changed its members to
reviewer and tester, then cleared the text and pressed Ctrl+S. Settings
said nothing was saved. **Discard** returned to reviewer and tester.
**Restore** returned to researcher and reviewer. **Back to teams**
focused the name field. The focus rings, controls, JSON, path and notices
were readable. All 30 frames matched the earlier run on `592de425e6`
pixel for pixel. The synthetic history used identical short revision
prefixes and distinct times. The service tests used real Git revisions.

The [Settings keyboard checks](../../apps/lever-settings/src/tree_tests.rs)
opened a personal skill and switched to a role and team with the same
name. Closing named the three unsaved edits. Escape preserved each
draft. The gallery’s project guidance listed the skill alone among
those three files.

## Check results

A check that removed a Model from the catalogue timed out while
waiting for the scripted harness. The fixture cleared old harness
calls before requesting the new catalogue. All 15 checks of returning
teammates passed in each of ten runs.

One [Stop check](../../lever/tests/in_process/service_in_process/catalog/lookup/project_probes.rs)
depends on stopping a thread between two setup commands. It missed
that interval in a wider selection with 468 passes. In 20 runs of
that check alone, eight failed on `3afbcd13d4`. One of 20 failed on
the corresponding unmodified `main` revision `c273cd69a7`. The two
runs used different workers, so the counts cannot establish a change
in frequency. The Stop check passed in the full Lever run on
`ea13985a81`.

After integrating selective undo and the open delegate controls,
563 focused library, service and terminal checks passed. Another
124 checks covered skills, handoffs, returning teammates and recovery.
These selections overlap with the crate totals.

The full Lever run included the Agent home and shared MCP tests.
The focused selection passed all 159 on `ea13985a81` and again on
`ee2a541d09`. The latter covered hyphenated placeholders, issue numbers
beside “basic”, typed fields in code blocks and a Basic value assigned
to a header. With the extra check for literals assigned to typed fields,
all 160 passed on `025054d221`. Only role validation and its tests
differed from the full run. Both follow-ups passed formatting, Clippy
and workspace guardrails. The full run was not repeated on either.

The [crate checks](../architecture.md#running-the-checks) covered these
packages. The first two runs both include the protocol tests.
The caller packages and Remote checks used their sources from
`a621088db9`. The working tree differed from that revision only in
Lever’s role validation and its tests.

| Packages | Passed | Ignored |
| --- | ---: | ---: |
| Lever and protocol | 6,763 | 111 |
| Protocol, Lever Settings, shell and terminal client | 4,514 | 5 |
| Remote | 193 | 15 |

Formatting, Clippy, documentation checks and workspace guardrails
passed. Kani verified the 30 existing protocol harnesses and the one
Remote harness. The 50 drawer tests and the selective undo driver test
passed. The Python compilation and lint check passed with Ruff 0.17.7.
The service checks made actual Lever requests. The galleries used fixed
data. These checks did not measure speed.
