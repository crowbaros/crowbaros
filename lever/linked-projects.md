# Link a project and return to work on its machine

A link associates two existing projects. Each keeps its own files, folders,
conversation and history. A thread opened through the link stays on its
own machine. The other machine can read shared messages, start an
independent thread, reply and stop the working turn while the person on
the owner keeps a project route open.

## Choose the folders

[Pair the machines](fleet.md#pair-once). Open each project locally and use
`crowbar-agent home projects` for the project IDs. Check the full public
machine IDs with `crowbar-agent fleet list`. Two machines may have the same
name. In the commands below, `ID` is always the **other machine's** public
ID. `LOCAL` is the visitor's project. `PROJECT` is the owner's project.

1. On the owner, run `crowbar-agent fleet share-project ID PROJECT IP:PORT`.
   Choose a local IP address. Port 0 chooses a free port. Leave that
   terminal open. Anyone using the paired machine as its person can
   read shared text and submit work under the owner's project access
   while this route is open. Check the project, harness and access first.
2. On the visitor, open the local project's menu. Press Ctrl+Shift+P
   from one of its threads or find the project with Ctrl+P. Choose the
   **Paired machines** link button or press Alt+M. Choose the other
   machine, enter the address the owner shows, and press Enter.
3. Check both folders. Lever suggests a match when the checked Git
   working folders have the same origin host and repository path.
   It compares a digest specific to this pairing. It omits user information,
   query strings and fragments, and contacts no Git server. A match can
   refer to an unrelated checkout. Confirm **Link folders** only after
   checking the destination. Ordinary folders use the same review.
4. To do this from a terminal on the visitor, run
   `crowbar-agent fleet inspect ID IP:PORT`, then
   `crowbar-agent fleet link LOCAL ID IP:PORT PROJECT`. The link command
   checks the owner again. Compare the full machine ID, project ID, folder
   path and folder ID with the inspection. A replacement folder can have
   the same path and project ID. If the folder ID changed, cancel with
   Ctrl+D and check the new folder on the owner. To confirm, wait for the
   prompt and type `yes`. The command clears earlier input and requires
   the review and confirmation to take place in a terminal.

Use **Check address** or repeat the link command to update a changed
address for the same pairing and folder. One project here has at most
one link per owner. To correct a mistaken match, choose **Unlink…** or
run `crowbar-agent fleet unlink LOCAL ID` and link again. This works
offline. Neither unlinking nor closing a route stops accepted work.
Unlinking removes the association on this machine. Ctrl+C on the owner
ends access through that route. [Removing the pairing](fleet.md#answer-one-question)
revokes trust and requires a new pairing and a new link.

For a [read-only assignment on a project goal](fleet-tasks.md#send-part-of-a-project-goal),
keep the goal open here and use **Send to machine**. The other person
offers a thread with `fleet accept`. The saved link identifies the project
but gives no right to start an assignment. Its receipt comes back to the
goal, including which copy the other machine checked.

## Start, read and reply

On **Paired machines**, choose **New thread here** for the local project
or open the linked project on the named owner. Tab and Shift+Tab move
between controls. Enter chooses a control or searches the owner's titles
and shared messages. Choose **New thread** to start there, or open a
result and choose **Reply**. Check the owner, folder, harness and access.
Enter makes a new line in the message. Ctrl+Enter sends it. Use **Refresh**
to read progress and **Earlier turns** for older text. Answer requests for
access, credentials, Shares or a decision on the owner. Escape goes back
one step. Closing the project menu returns to the original local draft.
If a search fails, its results stay incomplete even after you open a
draft and go back. Search again when the owner is reachable.

Send plain text up to 16 KiB. A message can start with a path such as
`/etc/hosts`. Use harness slash commands on the owning machine. Remove
control characters other than tabs and line breaks, and remove text
direction marks. Wait for the current turn to finish before replying.
If it needs a decision, answer the request on the owner first.

The terminal takes the same owner and project on each visit. Quote
messages and queries containing spaces. Keep private text out of shell
history. A key identifies **one** submission for these machines and
pairing. Use a fresh key of 1 to 128 ASCII letters, digits, dots, hyphens
or underscores for each new message.

| Command after `crowbar-agent fleet` | What it does |
| --- | --- |
| `links [LOCAL]` | Read saved machine, project and address details here, even when the owner is unavailable. |
| `threads LOCAL ID [QUERY]` | Search the shared folder on this owner. A failed contact leaves results incomplete. |
| `launch LOCAL ID KEY MESSAGE [--require-images]` | Start an independent thread in the owner's primary folder. The optional flag requires image generation there. |
| `open LOCAL ID THREAD [BEFORE]` | Read the latest page or the turns preceding the returned number. |
| `reply LOCAL ID THREAD KEY MESSAGE` | Check the current thread choices and send to that owner. |
| `resolve LOCAL ID KEY` | Look up a receipt without starting or replying. |
| `stop LOCAL ID THREAD TURN` | Ask the owner to stop that exact working turn. Reopen the record to see the outcome. |

A launch never binds a second project conversation or creates a task
group. The receipt includes the owner's ID, project, folder, thread,
turn and starting choices, including the switches the harness uses. The
terminal prints a return command. A local thread with the same ID is a
different record. After the harness responds, the owner verifies that
the access and starting choices still match. If they changed while you
waited, refresh the destination and review the new choices before sending.
A switch the selected Model does not offer stays unused. **Require images**
needs both an image provider or harness in the folder and writable access
for the thread. Lever never changes permissions to meet this requirement.
On the owner, Stop all also cancels pending launches and replies while
Lever checks a folder, image capability or harness. The route stays open.

### When a connection closes

If the owner cannot be reached, check the route and saved link. If the
folder changed, inspect it on the owner and review the link again.
If a harness, Model or capability is unavailable, check its installation,
sign-in and project restrictions there. No launch switches machines or
widens access. A project link never authorizes software installation.
If **More threads** fails, the drawer keeps the pages you already opened.
Use **More threads** again to retry that page.

The drawer saves an outgoing message locally before dispatch and keeps
its key until it receives confirmation. Return through the same link
and choose **Check receipt** if the connection was lost. In the terminal,
use `resolve` with the original key, including after restarting. If the
request or receipt check times out, the owner may still be checking the
harness or processing the message. Wait and check the same receipt again.

A missing receipt means no acceptance was found yet. Retry only that
message with the same key.
A retired key means the owner accepted the message and the thread is no
longer available at this destination. Check the original machine. Use
**Edit as new** only if you intend to submit a separate message. The
drawer checks the owner's current choices first. If the check fails,
it keeps the message and its original key.

After a missing or retired receipt, choose **Copy text** to keep the
message elsewhere, even if the original thread is gone. **Discard…**
asks for confirmation and removes only the local draft. Press Escape
to keep it. To send the text somewhere else, choose the destination
and paste it into a new message. An unsent reply stays editable while
the owner is offline. Reopen its original thread to send it.

If a link is removed, the pairing changes or you link a replacement
folder, open **Paired machines** in the original local project. Choose
**Review saved draft** or **Review saved reply** to copy the text or
discard the local draft. If it has a message key, check the original
machine for acceptance before sending again. The new destination never
inherits the old draft.

## Carry reviewed definitions

Use the [Agent's home](README.md#personal-instructions-and-skills)
separately. Linking does not transfer files or sync the repository.

1. On the machine whose choices to reuse, run
   `crowbar-agent fleet save-project LOCAL`. Add `--action ACTION` for
   each saved action to include, using its ID. Give each action a
   distinct name and ID. To replace a definition,
   read it first and pass `--expect REV`. Use simple commands with
   relative paths in the primary folder. Check for private arguments.
   Git retains old versions.
2. Use [a separate definition route](fleet-home.md) to offer
   `project/LOCAL/project.json` and any project instructions, skills,
   [roles or teams](README.md#named-teams).
   Choose **Projects** in Lever Settings on the receiving machine or
   run `crowbar-agent fleet sync-home ID IP:PORT --project LOCAL` with
   **its** local project ID. Review each mapped path and version.
3. To apply the saved project preferences here, check the receiving
   revision with `crowbar-agent home list`. Read
   `project/LOCAL/project.json` and run
   `crowbar-agent fleet use-project LOCAL ID REV --from-local`. Use the
   local project ID, the other machine's public ID and the full local
   revision. This reads only the preferences under the local project ID.

If you brought reviewed files into the Agent's home under their source
project ID yourself, use `crowbar-agent fleet use-project LOCAL ID REV`
without `--from-local`. The saved link identifies the source project.
This also copies missing project instructions, skills, roles and teams to the local
scope. Different definitions or actions with the same name or ID require
review. A storage failure can leave some edits saved. Check the current
revision before continuing.

The definition carries the name, icon, pin, preferred instance, Model,
effort, switches and selected action definitions. Access stays local.
New actions have no folder override, automatic copy setup or trusted
command. The receiving Lever verifies its own harness choices and
project revision. It scopes the reviewed instructions, skills, roles and
teams to the receiving project. A team carries no thread or result.
Check each saved harness, Model and effort against local targets before
giving work. Use `crowbar-agent home resolve --project LOCAL`
to check the result.

An example of the portable file follows.

```json
{"name":"Book","icon":"pencil","pinned":true,"actions":[{"id":"check","name":"Check","command":"make check"}]}
```

## Client contract

Use the [version 1 framing](README.md#channels-and-framing) and the
[linked project types](../libs/crowbar-protocol/src/lever/fleet/projects.rs).
Only the person socket can begin a `FleetRequest::ShareProject` with
`pair`, `project` and `listen`. On `SharingProject`, check the pair and
project and keep `Wait` open on that connection. Existing verification and
question routes confer no project access.

A person using the terminal or the drawer can send `LinkedProjectRequest`
on the person or surface socket. Lever rejects requests from a thread,
an unidentified caller or a tool. An empty list exchange looks like this.

```json
{"op":"linked-project","action":"links"}
```

```json
{"reply":"linked-project","result":"links","links":[],"pairs":[]}
```

| Action | Required data and response |
| --- | --- |
| `links` | Optional `local` filter. Returns saved `links` and current `pairs`. |
| `inspect` | Give a `destination` with the complete pair and numeric address. `inspected` returns the `offer` and local project ID `suggestions`. |
| `link` | Give `local`, `destination` and the complete offered `place`. Lever verifies it again before returning the saved `link` in `linked`. |
| `unlink` | Give the exact saved `link`. `unlinked` echoes the removed link. |
| `visit` | Give the saved `link` and an `operation`. `visited` echoes the link and carries the owner's `response`. |

A place includes the machine ID, project ID, actual primary path and
folder identity. Carry it unchanged with the thread ID in every
`OwnedThread`. Only Lever makes a network `FleetCall::Project`. Raw
`Contact` cannot bypass a link. Compare the entire link and call
`operation.accepts(&link.place, &response)` before using a result.

These are example `operation` values inside a visit. Take `expected`
from the owner's project or thread, including its access. The final
example asks for the first message's receipt.

```json
{"visit":"launch","key":"page-1","text":"Check the last page","expected":{"instance":"fixture","mode":"read-only"},"require_images":false}
```

```json
{"visit":"resolve","key":"page-1"}
```

The owner checks the actual folder and applicable policy at acceptance.
It commits the receipt with the turn. Reusing the key for a different
payload fails. A receipt names the owner's thread and accepted turn.
The projected record contains ordinary person messages and answers in
this primary folder. Side history, including after making a Side thread
independent, assignments, archived threads, working copies and tool
details stay on the owner. A turn with a request, steer, attachment or
Share stays there too. The visitor sees the status while a turn or its
subagents work. Stop is available only while the owner has a working
turn. Refresh the thread to see newly shared messages. Only finished
turns can appear in a read or search. Lever checks the full text before
shortening a turn and hides titles based on withheld turns, including a
title rewritten from later messages. Titles with unknown sources, such
as a name from a newly discovered external session, stay on the owner.
An ordinary answer can include sensitive text, such as output the Agent
quotes from its shell. Review a project before sharing it.

Search accepts up to 512 bytes and returns at most 12 matches per page.
Pass `next` as `offset` with the same query. Open returns up to eight
turns. Pass `before` back to read earlier turns. `partial` marks shortened
text. Search covers the same excerpts. A message is limited to 16 KiB.
The owner can answer `unavailable` with a reason. A timeout or an
incomplete search is never evidence of an empty project.
