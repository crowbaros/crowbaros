# Seven project requests from the drawer and terminal

This is the scripted [local project workflow](lever-project-workflow.md)
check for [#1046](https://github.com/crowbaros/crowbaros/issues/1046)
on 2026-12-30 UTC. The base on `main` was
`a6d0d3fe55098d5e56504ed3ae59e57c1e915050`. The in-process checks ran at
`b990278cdfe045eea38ef727e57b38afc24674d0`. The fresh desktop build
and terminal project checks ran at
`151dcab18d8e0bfcface9cbc69aa9df772cecd01`. Only the integration tests
and documentation differed between these revisions. Both used the
production code from the base.

## Same seven sends, two ways

Each run used a fresh store, a disposable Git project and a second
folder outside Git. The [seven requests](../../lever/tests/in_process/service_in_process/conversations/goals/workflow/requests.rs)
kept the same senders, text, order, scripted answers and restart point.
The harness supported steering in both runs.

| Observed per run | Independent threads | Project conversations |
| --- | ---: | ---: |
| Manual switches of target thread | 4 | 2 |
| Changes of thread or goal | 4 | 4 |
| Interrupted turns after restart | 2 | 2 |
| Requests in the wrong place | 0 | 0 |
| Completions without matching evidence | 0 | 0 |

Each client's first send set its starting destination for the two
switch counts. The drawer went from notes to the ending. The terminal
targeted references twice, then citation, ending (for the appendix)
and the manuscript. Project sends 2–6 explicitly selected a goal and
revision. In the shared thread the terminal changed goals twice, from
references to citation and then to the ending. Counting a change of
thread or goal once per send gives four target changes in each run.
No thread changed harness. Automatic goal selection, clicks, attention
and navigation time remain unmeasured.

The project run used four extra setup requests (one opening turn and
three goal additions). Independent threads used none. Correction,
withdrawal and Stop took five requests with independent threads
(two withdrawals, one accepted correction by steering and two Stops)
and two with project conversations (**Correct goal** and **Stop goal**).
The counts exclude these controls, the permission check, receipt retries
and the follow-up after restart.

In each run, five of the seven sends started one turn apiece. With
independent threads the harness also declined two steering attempts as
busy. Lever queued the repeat check and the appendix. In the project
conversation Lever queued them without calling the harness. Both runs
withdrew them. Lever requested one cancellation, for the references
session, before the harness acknowledged the stop. Stopping the
ending's wait left the citation running.

The notes answer matched `notes.md` and the ending matched `ending.md`.
The citation and manuscript turns were interrupted. The script fixed
the restart point and supplied the answers and files. The last three
rows check that Lever saved the expected turns, destinations and
evidence under those conditions. They give no estimate of error rates
in everyday use.

The drawer tried one answer from the notes thread while the citation
waited for permission. Lever rejected it. The answer on the citation
thread alone reached the harness.

The project conversation sent references, ending and citation in that
order. [The two citation tasks](../../lever/tests/in_process/service_in_process/conversations/goals/workflow/dependency.rs)
had an explicit dependency. The citation had no child during the lookup.
When the lookup finished, the second prompt's context carried the
first task's ID and its page 17 finding. When the lookup emitted the same
text and then failed, the second task failed without a child or prompt.

After restart the successful group still held both answers. Reading
the receipts started no work. The ending's wait stayed on hold after
notifications. References and ending were at revision 2 and citation
at revision 1, with the two child destinations still linked. A new
turn reported only the change to `chapter.md`. A separate check held
a result through reconnect and returned it once on explicit recovery.

Each of the [three workflow tests](lever-project-workflow.md#run-the-deterministic-check)
passed 30 times, for 90 passes and no failures. Each repetition used
one CPU core. All 51 terminal project tests passed.

In a separate temporary build, **Correct goal** skipped the running
turn when cancelling work. The comparison failed at the missing
cancellation before the harness could acknowledge the stop.

## Desktop

Each of the [five scenarios](lever-project-workflow.md#desktop-route)
ran in a fresh guest from one build. I checked `desktop.log` and
`results.json` against the numbered captures in order.
The drawer, Lever and `crowbar-agent` ran with synthetic projects and
scripted replies. All 278 checks passed across 148 captures.

| Scenario | Checks passed | Captures inspected |
| --- | ---: | ---: |
| `project-desktop` | 62 | 61 |
| `project-capacity` | 22 | 6 |
| `assignment-recovery` | 25 | 10 |
| `drafts` | 27 | 10 |
| `drawer` | 142 | 61 |

**Project desktop, 01–21.** With two files selected, Ctrl+Shift+A,
Ctrl+P and Ctrl+Enter showed their destination in Atlas. The staged
preview shortened the second path. Opening the quote showed both full
paths. Viewer offered both the project conversation and a fresh thread.
One Editor selection went to Beacon and another to the existing Atlas
thread. **Show window** opened the map terminal and Super+L brought
back its unanswered request. **Not now** left a **Not shared** receipt.
The checks found no unshared text in the scripted requests. Sending
`Continue the map review` twice from the terminal with the same key left
one new turn in Atlas. The Beacon note stayed unsent.

**Goals, 22–46.** Ctrl+Shift+G opened the goals for that message. All
three fields returned on **Resume draft**. A conflicting terminal edit left
the drawer text intact beside the saved wording. **Stop goal** covered
turn 8 and one queued labels message. The follow-up showed **Not sent**,
the late reply set no wait and the other goal returned its map key.
Alt+Left restored focus to **Source**. A correction marked both earlier
destinations for review and retrying it caused no extra send. After
a change to `proof.txt`, the drawer and terminal agreed on a single
return at turn 12. Editing and then removing the file changed the
evidence from **Unchanged** to **Stale** to **Unavailable**. The
observation of 9 bytes and the link to that return stayed in place.

**Project capacity, 01–06.** An independent parent used the project's
only place. Ctrl+Shift+G and Down showed both positions.
Stopping references moved the ending from second to first. Correcting
the ending left only revision 2 waiting. Only the index and the shorter
ending reached the delegates, once each. The terminal agreed on order,
owners and counts. Removing the override showed the default limit of
two and no running or waiting work. The scroll area cut through adjacent
lines at its edges. The selected queue position, reason and Stop controls
were readable. Estimated cost remained unknown.

**Assignment recovery, 00–08.** Ctrl+Shift+L opened one group of
three unsent assignments. Alt+Left returned to the Notes draft and
typing appended once. The second answer appeared beside two Resume
controls. The parent received the findings in assignment order in one
report. The scripted Codex server did not offer suggested replies.
For a later interrupted prompt, **Send again** warned that a repeat
could duplicate an action or charge. Stopping that group from the
terminal removed the retry. After restart the last progress remained
visible. No prompt or result repeated.

**Drafts, 01–10.** A quote and an attachment stayed with the chapter
outline across restarts. Typing continued at the caret in a separate
window and with no harness enabled. After a disconnect before delivery,
the **No project** message was still editable. Interrupting the next
two sends on opposite sides of the receipt left two threads with one
answer each. The references follow-up stayed in the composer. The last
list showed both Manuscript drafts and the follow-up in its own thread.

**Drawer, 01–18.** Ctrl+P showed distinct primary and additional
folders. The two Manuscript entries had different paths. All five
projects survived restart. An unavailable Model and a missing folder
each kept the original draft unsent. The folder review showed the full path
where the composer shortened it. Back in the repository, **1 working**
stayed visible on the folded project as three other threads finished.
Expanding the list showed separate Stop and details controls.

**Incoming decisions, 19–28b.** With the drawer closed, two requests
arrived and the terminal kept the keyboard. Hovering over **Waiting**
and opening **Agent Activity** both showed two. The drawer listed one
per folded project. **Allow once** completed only Manuscript.
Ctrl+Shift+L opened the remaining request. When another selected request
was withdrawn, the outline stayed on **No longer waiting**. Esc and
typing extended the original unsent draft. Stopping the waiting row
cleared it in the terminal too.

**Sample input, 29–37.** The form masked the sample passphrase until
the reveal button was used. Declining from the other client cleared the
unfinished entry and further typing stayed out of the composer. The
last request stayed open after its turn ended. Submitting it left a
**Provided** receipt and one follow-up. Closing the drawer restored
the keyboard to the terminal.

## Limits

The [separate project gallery check](https://github.com/crowbaros/crowbaros/pull/2123)
at `a64e2fca11` covered Dark and Light at widths of 360, 760 and 1,024
pixels, including larger text at the two wider sizes. I did not repeat
it in this run. No live Model took part. Live focus during incoming
updates, project capacity, recovery, cost and timing remain unmeasured.
