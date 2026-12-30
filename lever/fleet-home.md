# Review definitions from a paired machine

Use this when you want the same instructions, skills, roles, teams or
project preferences on two machines. Choose the saved files to offer on
one. Compare each with its local version on the other. Each save makes a
local commit in the [Agent's home](README.md#personal-instructions-and-skills).
Pairing, linking a project and starting Lever transfer no definitions.

## Offer saved files

1. [Pair the machines](fleet.md#pair-once). Run `crowbar-agent fleet list`
   on both. In each command, use the **other** machine's full public ID.
   Names can repeat.
2. On the sending machine run `crowbar-agent home list`. Pick up to 16
   different paths. Use a local IP address reachable from the other
   machine. Port 0 asks for a free port.

   ```sh
   crowbar-agent fleet share-home RECEIVER_ID IP:0 global/instructions/style.md global/skills/check/SKILL.md
   ```

3. Check the machine IDs, paths, saved revision and text in the terminal.
   Check for private information, including in commands and links.
   Lever refuses recognized credentials, private file references and
   Shares. A refusal names the file when its path is safe to show.
   Lever cannot recognize every secret in prose. Anyone acting as the
   person on the selected machine can read every offered file while the
   route is open. Type `yes` at the prompt to open it.
4. Leave that terminal open. Use the address and port it prints. Ctrl+C
   closes the route. Making another commit on the source invalidates the
   offer. Start a new one to share a later version.

To share a removal, use `--removed PATH` in place of that path. Repeat the
option for each removal. The path must be absent at the offered revision
and have a saved deletion in its history. The offer identifies the deletion
without sending the old text. Leaving a path out never removes it.

## Compare and save

In **Lever Settings**, choose **General** for global, machine and harness
definitions. For a [linked project](linked-projects.md#choose-the-folders),
open **Projects** and choose the local project. In the drawer, the project's
instructions lead to the same settings. Choose **Review…** beside
**From a paired machine**, enter the sharing address, check the machine ID
and choose **Inspect**. Choose **Review** or **Review removal** on one row.

Read both versions and check the local path. Quotes, tabs and backslashes
appear as written. A carriage return appears as `⟦CR⟧`. Other hidden
characters show their Unicode code point, such as `⟦U+200B⟧`. A literal
`⟦` appears twice so a label in the text stays distinct from a control.
**Save here** creates a file.
**Replace here** keeps the earlier version in local history. **Remove here**
records a local removal. **Skip** or Escape leaves that file alone. Tab and
Shift+Tab move between controls. Enter chooses the focused control. Use
the arrow keys, Page Up, Page Down, Home and End to read long definitions.
Back returns to the list, the address or the settings you came from. An
unfinished instruction, skill, role or team draft stays in the editor with
a warning if its saved text changed. If Lever disconnects during a save,
wait for the result. If the save is unconfirmed, the warning stays visible
through reconnection. Check that file's history before trying again.

In a terminal, inspect the offered paths and revision before asking to
review the contents.

```sh
crowbar-agent fleet inspect-home SENDER_ID IP:PORT
crowbar-agent fleet sync-home SENDER_ID IP:PORT global/instructions/style.md
crowbar-agent fleet sync-home SENDER_ID IP:PORT --project LOCAL project/SOURCE/instructions/project.md
```

Omit the paths to review the whole offer. Include `--project LOCAL` when
receiving project files. Replace `LOCAL` in the printed command with the
receiving project ID from `crowbar-agent fleet links`. For several projects,
use the printed commands for one link at a time. A missing path, mismatched
link or archived project stops the command before the first save.
At each prompt type `yes` to make just that change, `skip` to keep the
local version and continue, or `cancel` to end the review. Wait for each
prompt. Both commands that ask for confirmation refuse piped input.
Ctrl+D on an empty line ends a review.

Global, machine and harness paths keep their exact scope. A machine label
or harness ID must match here for its definitions to apply. Project paths
keep their kind and name under the linked **local** project ID. Saving
`project.json` leaves the project settings alone until you
[apply the preferences](linked-projects.md#carry-reviewed-definitions).
At the end of the review, the terminal checks those choices again and
prints the apply command with the final local revision.
Check which definitions win with `crowbar-agent home resolve` and the
appropriate `--machine`, `--harness` or `--project` option.

A [team](README.md#named-teams) names its roles. Offer each personal role
as a separate file and review it separately, even if the role and team
have the same name. Check the roles and Models available here before
giving work. Saving a team starts no work and brings over no threads,
results or access.

A [personal skill](README.md#what-a-session-is-given) follows the same
rules as one you write here. At its next start, a supported harness can
see the name and description of each applicable skill that fits and ask
for its text. A running session keeps the version it started with, even
after a replacement or removal. Saving grants no new access.

## Changes during review

A difference at the same path needs a choice. To combine the versions,
skip that file and use the [local editing commands](client/README.md#personal-instructions-and-skills).
An identical version needs no save. Earlier saves stand if you stop,
lose the connection or hit a conflict. Check `crowbar-agent home history PATH`
if a save was interrupted. Start a fresh review after a local edit. Check
the file and Git staging area if there are unsaved changes. To undo a
removal use `crowbar-agent home recover PATH REV` with a local revision
that held the file. To replace a saved file during recovery, add
`--expect CURRENT`.

Use `crowbar-agent fleet remove ID` on either end to stop further contacts.
A new pairing requires a new offer and review. Removing a pairing or link
cannot recall text already read or undo a completed save.

## Person socket

Use the [fleet contract](fleet.md#contract-for-lever-clients) and
[definition messages](../libs/crowbar-protocol/src/lever/fleet/home.rs).

- `ShareHome` takes a confirmed pair, listen address and `HomeSelection`.
  Each entry specifies a typed path and, for a removal, the deletion's
  commit ID. Lever checks the current committed tree. Inspect the
  `SharingHome` reply and keep `Wait` open on that connection.
- `Contact` with `Home(Inspect)` returns the offer. Check the destination
  and `comes_from`. Every read is bound to the reversed pair, fresh
  route, exact selection, path and byte offset. Only the home route
  serves definitions. Clients cannot request raw chunks on a local socket.
- `ReviewHome` takes the destination, offer, chosen path and, for project
  scope only, the saved link. Check `HomeReview::answers`. Show the source
  and target, versions and complete text or removal. Keep the connection
  open. Send `Cancel` or close it to discard the comparison.
- `ApplyHome` takes only the confirmation from that comparison on that
  connection. Lever contacts the source again, compares the complete
  contents and checks the current link. The usual local save checks the
  reviewed file against its saved version, working file and index. Success
  returns `Reply::AgentHome(AgentHomeReply::Saved { path, revision })`.
  The revision belongs to the receiving machine.

Each authenticated network exchange stays within the fleet frame limit.
A UTF-8 chunk carries up to 16 KiB. The Kani proof for `chunk_fits` covers
all byte offsets and lengths representable by `usize` and both continuation
flags. Each accepted chunk advances the offset within 64 KiB without
overflow. A nonfinal chunk leaves room for more and fills all but at most
three bytes of the 16 KiB allowance, enough to avoid splitting a character.
The worker checks the complete definition before showing it.

Only the selected paths, version IDs and saved definitions or removals
travel. Git objects, working files, folder associations, logins, permissions,
command trust, repository guidance and thread history stay local. There is
no background listener or automatic merge.
