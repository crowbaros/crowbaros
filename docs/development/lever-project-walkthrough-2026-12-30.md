# From a folded project to a checked result

On December 30, 2026, four questions from one folded project heading
started four independent threads. Two of three interrupted sends
reached the Model, once each. A passing check in one delegate’s copy
left the project unverified until the combined chapter passed its own
check in the destination.

The regression checks for [#1046](https://github.com/crowbaros/crowbaros/issues/1046)
covered folders, first messages, drafts, requests and history from the
[project walkthrough](lever-project-issues.md#first-milestone-walkthrough)
along with direct links and the local copy checks for
[#2027](https://github.com/crowbaros/crowbaros/issues/2027). The desktop
checks used synthetic projects and scripted answers on `main` at
`b96c318745`, based on `4fcc419f4e`. The first four routes shared one
fresh build. The direct link check used a separate fresh build of the
same revision. Each route ran in its own guest.

```sh
python3 lab/void/desktop_check.py --only delegate-copies,drawer,drafts,project-history
python3 lab/void/desktop_check.py --only thread-links
```

| Route | Checks passed | Numbered drawer captures inspected |
| --- | ---: | ---: |
| [delegate-copies](../../lab/void/README.md#review-delegates-in-copies) | 69 | 23 |
| [drawer](../../lab/void/README.md#review-a-drawer-change) | 142 | 61 |
| [drafts](../../lab/void/README.md#review-draft-recovery) | 27 | 10 |
| [project-history](../../lab/void/README.md#review-project-history) | 29 | 4 |
| [thread-links](../../lab/void/README.md#review-a-thread-link) | 14 | 4 |

Each `run.json` identified a clean checkout. All 281 checks in the five
`results.json` files passed and appeared in the corresponding
`desktop.log`. Each guest’s shell, Fulcrum, Lever, terminal client and
launcher matched its build. The 102 numbered captures were counted
from the images inspected in order, including the drawer’s activity
previews and the separate window in `drafts`.

## Start with a folder

Opening the CrowbarOS repository and ordinary folders left the existing
files alone and started no thread or Model. An alias opened the same
project. Two folders named Manuscript had different paths and remained
separate projects. Creating an empty folder and cloning a repository
brought the total to five projects. Restarting Lever restored all five.
The first question ran at home under **No project**.

The **+** beside folded CrowbarOS opened an empty draft with the
composer ready for typing. The draft kept Spare One at High effort
while Ctrl+Shift+P switched to each Manuscript by path. One lacked
that Model. The other folder went missing. Each refusal explained
the problem and kept the message unsent. Escape returned from folder
recovery to the draft. Once the folder was back, Enter showed the
incompatible Model again. No refusal created a thread. Back in
CrowbarOS the first question reached Spare One at High effort.

With that turn still running, Ctrl+L, Down to **+** and Enter started
one more draft. Clicking **+** started two more without unfolding the
project. Each first message reached the Model once, in its own thread
in the repository. Unfolding showed all four threads. The running
row had room for both Stop and details. **New thread** from the list
returned to **No project** and the home Model. Of two starts in the
terminal, only the one in a CrowbarOS subfolder belonged to the
project. It kept that exact subfolder. The other ran at home.

## Leave work open

Two projects asked for a decision while the drawer was down. The
terminal kept focus. **2 waiting** showed both sources without unfolding
either project. **Allow once** completed only the Manuscript request.
**Back** returned to the draft and typing continued there. Ctrl+Shift+L
opened the remaining request directly. Alt+Left returned to the draft.
With two requests again, withdrawing the highlighted one left the
focus outline on **No longer waiting**. Enter kept the chooser open.
Escape returned to the draft. Stopping the remaining thread from
the list cleared the terminal’s waiting count without opening the
thread.

In `drafts`, Manuscript was a repository. Its two drafts used different
OpenCode instances, Models and efforts. The first carried a quote and
a document. The home draft inherited its harness and had no explicit
Model or effort. Switching to Artwork and back kept all three drafts.
The first accepted one letter on each return after hiding the drawer,
popping it out, docking it and restarting Lever and the shell.

In `drawer-drafts-04-offline.png`, Lever was connected. With both
harnesses disabled, the drawer showed **No harness is on**. The
saved drafts each appeared once, with their text and staged material
intact. Editing them sent nothing. Enabling only the first harness
and pressing Enter on the other project draft left it editable and
queued nothing.

Three sends at home used three distinct keys. A test relay cut the
connection before delivery, leaving the draft editable and ending its
clipboard allowance. The other two cuts fell just before and just
after acknowledgement. The shell restarted during the first of those
two cuts. Frames 06–08 show the results after reconnection. Each
delivered message made one thread and one first turn. No allowance
returned. Restarting the shell again restored the answer and unsent
follow-up together. Both project drafts survived.

## Check access to history

In `project-history` the person saw five threads. A new thread at home
listed only itself and could not read the other home thread. In
CrowbarOS the Agent listed its own thread and a sibling and read the
sibling’s saved answer.

The script clicked **Copy** on a code block in Manuscript, opened
the CrowbarOS thread from the list and pasted with Ctrl+V. Only
“A blue heron” reached OpenCode on send. Neither adjacent sentence
went with it. The Model’s link to Manuscript gave it no access to
that thread. Its read returned “This thread is unavailable.”

Adding an overlapping folder made the CrowbarOS sibling’s ownership
ambiguous and blocked a read by ID. Choosing CrowbarOS restored
access. Archiving the sibling and then deleting it each blocked a
read. The deleted thread contributed neither a title nor a count.

## Follow a direct link

In `thread-links`, the answer in 01 showed **Stub thread** as **Done**
and **Missing** as **Unavailable**. Renaming the target updated the
link while the answer stayed open. With “keep these notes” in the
composer, three presses of Shift+Tab outlined **Pear count for chapter
two** in 02. Enter opened the renamed thread at “Count the pears” in
03. Returning through the list restored the draft. Clicking the link
opened the same thread.

After another return and deletion of the target, 04 showed **Old name**
and **Missing** as **Unavailable**. The draft and original answer stayed
intact. The transcript kept the original Markdown. Neither jump sent
another message.

## Choose and check the result

In `delegate-copies`, Alt+2 started two delegates in separate copies
of a repository. The first copy’s check passed. The project stayed
unchanged. The drawer and terminal offered the same three edits
across the two copies. Cancelling the preview kept both copies and
an intervening edit about buying a ticket online. It made no recovery
point.

The drawer and terminal showed **Proposed in copies**. Applying the
nine o’clock ferry from one copy and the gate from the other changed
the status to **Applied · no project check**. Running **Check the
chapter** in the project verified all three lines, including the
ticket edit. Both clients showed **Verified in project**. The goal
stayed open with the instruction **Wait before publishing**.

Adding a line about a window seat put that check out of date.
Recovery undid the selection and kept the intervening ticket edit,
the later seat edit, the Git index and both copies. Cancelling removal
kept the copies. Confirming removal of both kept the saved result
and its check. A refused copy and a copy stopped during preparation
each left the project alone and delivered no brief for that task.

In an ordinary folder, competing images could not be applied together.
An edit after preview blocked the stale choice. A fresh terminal
preview let the person apply only the selected chapter text and map.
The check for a noon departure failed, leaving the goal open and the
recovery point available. **Check the handout** passed for the chapter
and map in the folder. Revising the goal required another check. The
drawer showed the selection from revision 1, the passing check for
revision 2 and the earlier failure together.

## Project list in Dark and Light

The [project gallery](../../lab/void/README.md#review-the-project-list-in-both-themes)
ran separately at `6bf69b9769` on `main`, based on `b96c318745`.
`lab/void/project_gallery.py` used fixed shell records, including two
requests with the same ID in different threads. It ran without a
guest, Lever or a Model. I inspected all 60 captures in order.

| Layout | Text | Dark frames | Light frames |
| --- | --- | --- | --- |
| 360 × 960 drawer | Default | 01–10 | 31–40 |
| 760 × 960 drawer | Larger | 11–20 | 41–50 |
| 1,024 × 760 window | Larger | 21–30 | 51–60 |

In all six sequences the **Writing** and **Archive** prefixes
distinguished the two Manuscript folders even when names ended in an
ellipsis. The pin, **+**, waiting count and Stop controls stayed
distinct. Ctrl+L and Right outlined the expanded heading. Moving to
the working thread and pressing Right outlined its full title, which
wrapped over two lines at the default text size and five with larger
text. Ctrl+Shift+L outlined the first request. Both sources wrapped in
full. After Escape and a return through the list, the first keystroke
added one period to the draft, leaving “Check the closing paragraph.”

Shift+F10 opened the menu on **Focus on project**. In **Change icon**,
**Folder** had the focus and **Pencil** had the check mark. At 360
pixels the submenu covered part of the parent menu. Focusing Manuscript
kept **All projects** in view. End and Enter revealed three older rows
above **Lever Settings**, with the outline on the first. After Home
and F2, the name field showed “Second edition” as typed. The script
stopped before saving the name.

With larger text the lower edge of the list cut through secondary
details above the footer. Frames 13 and 43 showed only the top of
“tools” in **Instructions, skills and tools**. The full label was
visible after scrolling in 19 and 49. In the shorter window, 28
and 58 cut through the **Harness** line. The focused controls and
both request choices stayed readable.

## Shell and Lever tests

The [shell project tests](../../apps/shell/src/drawer/render/tests/projects.rs)
checked the accessible name **New thread in Books**, Ctrl+Shift+N on a
folded heading and the first keystroke in each draft. At 360 and 760
pixels, **Back** from a request restored the reading position, keyboard
focus and unsent text in a 12-turn thread. With 30 projects and 600
threads the counts included requests below the visible list and outside
the filter. The [link tests](../../apps/shell/src/drawer/render/tests/thread_links.rs)
kept both drafts on jumps between parent and delegate. Archived,
missing and disconnected targets did not open.

Lever and terminal tests checked subfolder ownership, an ambiguous
folder and [the limits of an assignment](../../lever/tests/in_process/service_in_process/history.rs).
The [goal check](../../lever/tests/suite/projects/copies/integration/goals.rs)
covered conflicting edits and a stale preview. After Lever restarted,
repeating the apply request left a single receipt. Stopping the goal
blocked another comparison and left recovery available. Separate tests
checked [an interruption before the first write](../../lever/tests/in_process/service_in_process/conversations/goals/integration/settling.rs)
and [replacing the folder around a checked image](../../lever/tests/in_process/service_in_process/thread_actions/work/order/waiting/goal_returns/integration/notices/comparison/review.rs).

All five runs used `b96c318745`. The filters overlap, so the counts
stay separate. Each row gives the filters after `--` for one test run.
The shell used `-p crowbaros-shell`. Lever used
`-p crowbar-lever --test in_process --test suite --test terminal_client`.

| Package | Filters | Passed | Ignored |
| --- | --- | ---: | ---: |
| Shell | `thread_links:: direct_link open_draft plus_ folded_heading project_draft new_thread_in_project request_chooser reading_position project_capacity_ goal_integration_` | 108 | 0 |
| Shell | `render::tests::projects::` | 452 | 1 |
| Lever | `project_capacity_ goal_integration_` | 115 | 0 |
| Lever | `terminal_subfolders_are_recognized a_terminal_uses_the_projects_model history::project project_history assignment_history linked_thread read_thread thread_read thread_search side_history` | 9 | 3 |
| Lever | `an_assignment_never_becomes_a_route a_thread_cannot_obtain_history history_needs_the_live_bridge history::search history::chosen attached_side a_parent_can_read parent_reads assigned_answer` | 73 | 0 |

The ignored tests were the [shell search timing check](../../apps/shell/src/drawer/render/tests/projects/search/timing.rs)
and [search with installed Codex, Claude Code and OpenCode](../../lever/tests/suite/codex/thread_search.rs).

## Limits

The list and request chooser showed the keyboard focus outline.
Long folder paths were shortened above the composer and long answers
continued below the viewport. The scripted history refusal included
the tool’s raw JSON.

The desktop routes mixed pointer and keyboard on a 1280 × 960 display
in Dark. Only `drafts` included a popped-out window. The gallery
varied the theme, text and width for the project list. The full desktop
walkthrough was not repeated at those sizes, in Light or entirely by
keyboard.

Returning to a scrolled passage and counting requests offscreen or
outside a filter were shell tests only. The desktop runs did not
restart Lever and the whole desktop together to recover projects,
threads, drafts, reading positions and interrupted work. They did not
measure scale, timing, cost or sustained activity, use a hosted Model
or test the separate paired-goal and competing-version deliveries.
