# Projects in Lever

Open a folder with a manuscript in it. Start one thread to check sources
and a second to work on the ending. Leave a question half written and go
back to the desktop. A week later, open the project. The question is
still there, the sources are easy to find and the next thread can start
in the right folder with one press.

**Design for delivery.** The [vision](../VISION.md#projects) sets the
experience. The [architecture](../architecture.md#projects-in-lever)
sets ownership and access. The 54 decisions here have
[delivery dependencies and acceptance checks](lever-project-issues.md).
The [Lever tracker](https://github.com/crowbaros/crowbaros/issues/1046)
gives the work order. Each issue lists its blockers.
The [first milestone](lever-project-issues.md#first-milestone-walkthrough)
covers the whole trip from opening a folder to returning after a restart.

[Start a thread](#start-a-thread) · [Drawer](#the-project-drawer) ·
[Keys](#keyboard-and-focus) · [Knowledge](#what-a-thread-knows) ·
[Related threads](#related-threads) · [Files](#working-on-the-same-files) ·
[Settings](#managing-projects) · [Fleet](#paired-machines)

## What works today

Choose a project name in the drawer or launcher, or run
`crowbar-agent project "My book"` from any folder. The first message
in that conversation starts an ordinary thread. Lever remembers it by
project ID even if the name changes, the folder disappears, the project
is archived or either client restarts. The drawer and terminal return to
that same thread. Each client shows the folder or copy and access before
sending. Opening a project, reading it and restoring it start no work.

If both clients send first, Lever saves one binding and accepts compatible
messages in order. Reuse the same key after a lost reply. A refused send
keeps the draft available for review. Deleting the conversation or moving
it to another project releases the binding. Neither project takes an
existing thread as its conversation. The next first message starts fresh.
A thread without a project stays independent.

In the [project conversation](https://github.com/crowbaros/crowbaros/issues/2017),
record a [goal](https://github.com/crowbaros/crowbaros/issues/2018) from
one of your messages. Use **Project goals** in the drawer or
`crowbar-agent project "My book" --status` in the terminal. Try two
goals from one turn. Correct one in the other client and open its history
to compare the wording and the source. Leave a correction with Escape
and press D to resume it. Alt+C cancels just that draft. When the
conversation and its attached work are idle, finish one goal, then
reopen it. Neither action sends a message.
The other goal and your draft stay where you left them.

Send a message with `--for-goal GOAL --expect REV` in the terminal.
Queue one more message for that goal and another for the second.
Compare `--status` with **Stop scope** in the drawer. Press S for
[Stop goal](https://github.com/crowbaros/crowbaros/issues/2019) on
the first. Only the second goal's message goes through. R allows
new work for the stopped goal and starts nothing. Check the earlier
results and your draft.

Try [routing work](https://github.com/crowbaros/crowbaros/issues/2020)
in the project conversation. Ask a quick question, then ask for
references and two endings together. Follow each assignment from its
goal. Leave an important choice open and check that the Agent asks which
ending to use before acting. In the drawer press C to correct just the
endings. Check the earlier work before sending another message with M.
Compare the destination and access with `--status`. A retry of
`--correct-goal` with its original key must leave both goals and all
messages unchanged. The scripted Claude Code tests check the handoff
and receipts with predetermined choices. They cannot establish how a
live Model interprets the request.

The [desktop check](../../lab/void/README.md#check-a-desktop-change)
uses the `project-desktop` route with a scripted harness.

[Lever can start a thread in a directory](../../lever/README.md#send).
With a plain message the [terminal](../../lever/client/README.md) uses its working directory.
In the [drawer](../../apps/shell/README.md#how-it-behaves-on-the-desktop),
**New thread** starts in the focused project or, from **All projects**,
at home with **No project**. The **+** on a saved project opens a draft
in its primary folder. Change the destination in the draft header before
sending. The first message starts an independent
thread there, even while another thread works in that folder. The draft
then names that thread and offers a separate copy.
**Add project** opens a folder, creates one
or [clones a Git repository](../../libs/crowbar-actions/README.md#clone-a-git-repository)
before the first message. Review the remote and destination before cloning.
The drawer opens the completed checkout as an ordinary project.
[Lever remembers the project](../../lever/README.md#projects-open-project-add-project-folder-choose-project)
and recognizes work in its folders. **Make a project** can move an
existing thread and prepare a [session handoff](../../lever/README.md#make-project).

In an idle conversation, **Move…** or `Ctrl+Shift+M` compares
[keeping its history](../../lever/README.md#move-to-project) with
**Start fresh there** from selected text. **Undo move** can return the
same thread to its previous folder. In the project menu, **Recover folder**
checks a reconnected drive, locates a renamed folder or lets the person
review a replacement. The [move check](../../lab/void/README.md#review-project-moves-and-folder-recovery)
covers both choices and a lost reply.

Choose **Remove project…** in the heading menu and check the folder before
confirming. The project leaves the drawer, launcher and Lever Settings.
Files stay in place and work continues under **Other threads**. Losing
all registered folders also hides the project until one returns. For a
project you removed or a folder that moved, open **Recover projects**
with `Ctrl+P` and choose the project and folder to check.

Use **Mark finished** in an idle thread’s menu to leave it in the
list and search. **Mark active** or a new message reopens it. The
mark’s unread result only tells you that a turn ended.

**Archive project…** opens a review of the work that will stop. Check
the folder, requests, queued messages, reports, waits and schedules.
Cancel leaves them alone. Confirming first asks the windows these threads
have on your workspaces to close, and archives nothing while one stays
open. It then puts the project, threads and drafts away together. Files,
copies, notes and settings stay in place.
Choose **Archived** in `Ctrl+P` to inspect saved messages or restore a
project or thread. Threads you archived separately stay archived.
[Restore and Undo](../../lever/README.md#archive-and-delete) leave work
stopped, waits on hold and allowances off. The
[archive check](../../lab/void/README.md#review-project-archives)
includes both idle and running work.

Find a saved project in the launcher by name or folder. Open its
primary or additional folders in Files or a terminal. From Files,
Editor or Viewer, [Ask Agent](../../apps/shell/README.md#ask-agent)
stages a path or selection in the project conversation, fresh draft or
existing thread you choose. Review it before sending.
The drawer can return to the source window or the thread's Agent workspace.

**Threads** groups drafts and threads by project. Use the heading menu
to pin, move, rename or choose an icon for a project. **Focus on project**
limits the list and filter to one project. **All projects** brings the
other headings back. Open the disclosure to see drafts, the five most recent
threads and the selection. Older threads with drafts or waiting, working
or queued activity stay visible. **Show more** reveals the rest in groups
of five. **No project** starts open. The count above the list includes
requests in other projects and outside the filter. A sole request opens
directly. With several, choose one by its description, project, thread
and turn.
**Back** returns to the draft or reading position you left.

The drawer keeps several **Draft** rows, even in one project. The shell
restores their text, staged quotes and attachments, destination and choices
after a restart. They remain editable without a harness. On reconnect
the drawer [checks an interrupted first send](../../lever/README.md#resolve-draft)
before the person can try again. The [draft check](../../lab/void/README.md#review-draft-recovery)
exercises both sides of the acknowledgement.

The project menu opens [Lever Settings](../../apps/lever-settings/README.md)
on that project. Set the starting harness, Model, effort and mode there.
The drawer shows the source of each choice. Saved drafts keep explicit
picks across restarts. Other choices follow the project's current
preferences, then Lever Settings. Changing folders checks the choices
again and keeps the draft if one is unavailable. Existing threads keep
their choices.

A project works without instructions. To add some, choose **Project
settings** in its menu and write them under
[**Instructions**](../../apps/lever-settings/README.md#pages-and-live-sync).
The page keeps their history and lists what else applies with its source,
including guidance files in the folder. Each
[harness gets them](../../lever/README.md#what-a-session-is-given) when a
session starts. Another project's threads never do. A thread's details in the
drawer show what its session was given, the revision, whether that has
changed and which skills and tools Lever offers it. The
[instruction checks](lever-project-instructions-2026-12-23.md) cover the
real Codex, Claude Code and OpenCode CLIs.

Name a project's actions in Lever Settings or ask the Agent to prepare
them. The [project menu](../../apps/shell/README.md#how-it-behaves-on-the-desktop)
reviews the command and folder, runs it and follows its output. A run the
Agent starts appears in the same place.

The person and surface sockets can [prepare, list and cancel a project copy](../../lever/README.md#create-project-copy-project-copies-cancel-project-copy)
without a Model. The [copy checks](lever-project-copies-recheck-2026-12-16.md)
cover current work, clean local Git revisions, exclusions and failed
preparations. An [independent launch](../../lever/README.md#launch-thread)
from either socket or the Crowbar bridge can use the project folder,
prepare a separate copy or continue in an available managed copy.
Lever checks both the source and working folder, and keeps the copy
when a thread is deleted. A thread can also [give work in a
copy](../../lever/README.md#where-a-delegate-works). A draft and a fork in the
[drawer](../../apps/shell/README.md#where-a-draft-works) and
[`crowbar-agent launch`](../../lever/client/README.md#using-it) offer the
same choice of the project folder, a new copy or an available one. Before
sending they show the real folder, [who else works there](../../lever/README.md#check-work-folder)
and what a copy leaves out. Bringing work back belongs to
[stage 5](lever-project-issues.md#5-concurrent-work).

T3 Code's [thread guide](https://github.com/pingdotgg/t3code/blob/eadde95c0b5bbd1658f97f5a17e3c0ca8cabb394/docs/user/thread-sidebar.md)
separates starting in a project from grouping threads by project. The
useful combination here is direct creation on a project heading, an
editable destination in the draft and a way to find requests across
projects. CrowbarOS also needs a one-gesture path to unrelated help
from anywhere on the desktop.

## Start a thread

- **P35. First use.** Super+Space puts the keyboard in the message box.
  Show no setup wizard or empty project tree. Offer **Add project**
  without making it a step on the way to asking a question.
- **P01. A lasting place.** A named project can start empty, take an
  existing thread or hold many independent threads. Putting away its
  last thread leaves the project available.
- **P05. Ordinary folders.** Give a book, a collection of photographs
  and a repository the same ways to start and return. Reveal Git
  choices only where they apply.
- **P03. New thread.** In the all-projects view, **New thread** opens
  a focused draft with **No project** selected, even if the last thread
  worked in a project. In a focused project the button names that
  destination. The person can always select **No project** before sending.
- **P06. New thread in a project.** Keep a visible **+** on every project
  heading, even when folded. Give it the accessible name **New thread
  in** followed by the project name. Press the name to open the project
  conversation. A separate arrow folds or unfolds the list. Pressing
  **+** focuses a fresh draft there in one step.
  Show the destination in the draft header. Press it to find another
  project by name or path, see its folder and change it without losing text.
- **P13. Several drafts.** Reuse an empty draft for the same destination.
  Preserve each started draft separately with its text, quotes, attachments,
  harness, Model and other choices. Show it in the list as **Draft**.
  Restore it after restart. Nothing is sent until the person sends it.
- **P52. Offline use.** Open a project, read saved work, inspect notes,
  search and prepare drafts without starting a Model. If a harness,
  sign-in or machine is unavailable, explain what prevents sending and
  keep the draft usable.

## The project drawer

- **P02. One list.** Use collapsible project headings and an accessible
  **No project** section. Keep the current thread identifiable. At
  narrow widths use the full drawer for the list or the thread. When
  space permits, keep the list beside the thread. Apply the same rules
  to the pinned drawer and the separate window.
- **P07. One line per thread.** Lead with the title. Use the trailing
  space for a request, failure, working state, unread result or age.
  Distinguish a draft from a queued message. Keep the harness mark
  where useful. Make the full title, harness, Model, effort, folder,
  waits and attached work available by keyboard and pointer.
- **P08. Predictable order.** Pinned projects come first. Allow manual
  ordering. Otherwise use recent use, then recent activity inside each
  project. Preserve the row under the pointer or keyboard during updates.
  Remember which projects are folded.
- **P09. Long lists.** Start with the five most recently active threads
  in an expanded project. Also show the selection and every thread
  needing the person, once each. Keep drafts reachable. **Show more**
  reveals older work. Search covers the entire eligible history.
- **P10. Active, Finished and Archived.** The person marks work
  **Finished** when done for now. Keep it searchable and reopen it on a
  new message. Age and the end of a turn alone never finish a thread.
  An outstanding request stays visible. **Archive** puts work away
  deliberately. Make archived records reachable for inspection and restore.
- **P11. Attention across projects.** Above the list, show how many are
  waiting and working. One waiting request opens directly. Several open a
  list of the requests, each linked to its source, including a child or
  Side thread. A folded heading exposes the most urgent state and a count.
  The mark leads to the same work. Preserve access to Stop without drilling
  into details. Never open the drawer or steal focus on an update.
- **P12. Focus on a project.** Offer **Focus on project** from its menu.
  Show its drafts, active and finished threads and scoped search. **All
  projects** takes one action. Following a request elsewhere gives a way
  back to the focused project.
- **P14. Find a passage.** Search locally by project, folder, title or
  message text, within a project or across projects. Show the project,
  thread and matching excerpt. Open at that message with a way back to
  results. Distinguish no matches from work unavailable on another machine.
  When the person asks the Agent to [search across projects](../../lever/README.md#search-across-projects),
  include saved messages in threads without a project. Only the main
  session of a turn the person started can search and read its matches.
  Ask once for that turn, including in Auto. Full access proceeds directly.
  Show the search, the harness and Model receiving the text and a link to
  each thread read. Leave archived threads, attached Sides and tasks out.
  Keep the person's option to choose a single thread. Neither path gives
  control over a thread elsewhere.
- **P39. Recognition.** Start with a folder icon or monogram. Allow an
  icon, image or accent. Use it consistently in the list, search, draft
  and launcher. Preserve theme contrast and always provide a text name.
- **P44. Come back.** Remember the focused project and each project's
  last thread, expansion state, drafts, reading positions and open Side
  threads. Hiding, resizing, popping out or visiting another project
  preserves the person's place and keyboard focus.

### Keyboard and focus

**P38.** Every action has both a pointer and a keyboard path. The
palette searches projects, threads, messages and actions. While a picker
is open its navigation keys belong to it. Closing it returns focus to
the invoking control. Preserve the existing text editing shortcuts.

| Key | Effect in the drawer |
| --- | --- |
| Super+Space | Summon or put away the Agent, keeping the place and draft you left |
| Ctrl+K | Find a project, thread, saved message or command on this machine |
| Tab in search | Switch between the selected project and all projects |
| Ctrl+N | Start in the focused project, otherwise without a project |
| Ctrl+Shift+N | Start in the selected thread's project or on the focused project heading. Offer a project choice when neither names one |
| Ctrl+L | Focus the thread list. Enter on a project name opens its conversation |
| Ctrl+Shift+G | Read goals in the open project conversation. N starts one from the opening message of the latest turn you started. M targets a message, C corrects instructions, S stops the selected goal and R resumes a stopped goal |
| Tab on a project name | Focus its disclosure. Enter folds or unfolds the list |
| Ctrl+Shift+L | Open the waiting request or choose among several |
| Alt+Left | Return to search results from a match, or to previous work from a request or the thread list |
| Ctrl+O | Pop out or return to the drawer |
| Up and Down | Move through visible rows without opening them |
| Left and Right | Fold or unfold a project or a thread's details |
| Enter | Open the focused thread or activate the focused control |
| F2 | Rename the focused project or thread |
| Menu or Shift+F10 | Open the focused row's menu |
| Escape | Back out of the current interaction and keep unsent work |

## What a thread knows

Follow the [Lever defaults](lever-plan.md#defaults-for-building-lever)
and the findings from [Anthropic](../research/hone.md#anthropic--recheck-the-reason-for-each-intervention)
and [OpenAI](../research/hone.md#openai--help-the-agent-choose-and-finish).
Give the Agent the goal, relevant facts, real limits and a way to find
more. Let it choose the method. Preserve explicit instructions, checks,
permissions and Stop.

- **P04. Fresh start.** **New thread** works with the project's files and
  applicable instructions, skills and settings. Other threads' transcripts,
  assignments and allowances stay with them.
- **P17. Starting choices.** Resolve compatible choices for harness,
  Model, effort and starting mode in order. Use the person's explicit
  choice, then saved project preferences, then Lever Settings. Show where
  a choice came from and how to reset it. Preserve existing threads and
  recheck restrictions after a destination change.
- **P18. Optional instructions.** A project works without instructions.
  Let the person enable, edit or remove their own guidance by project
  through the Agent's home. Show what applies and where it comes from,
  including repository guidance. Respect instructions the harness already
  reads. Keep skill descriptions precise and additional detail on demand.
- **P19. Relevant history.** Let the Agent find earlier work in this
  project when useful and link to the passage it used. Going outside
  the project needs an explicit purpose from the person. Limit retrieval
  to that purpose. Keep the person's broader search separate.
- **P20. Optional project notes.** Keep human-readable decisions, facts,
  questions and references with links to sources. The person can write,
  inspect, correct or forget them and can ask the Agent to keep something.
  The Agent can suggest an addition. Make notes discoverable on demand.
  Avoid automatic transcript injection, compulsory reading, end-of-turn
  summaries or a routine memory-writing pass. Evaluate extra guidance
  against a specific failure and a baseline with [Hone](hone-plan.md#how-to-adjust-levers-defaults).
  Retire it when it no longer helps.

## Related threads

**P22.** Offer five ways to start related work. Show the relationship
and a link back to the source. **P50.** Stop follows attachment. A link
alone gives no control over another thread.

| Choice | Starting point | What comes back | Stop on the source |
| --- | --- | --- | --- |
| New thread in project | Fresh, even if another thread launches it | A link when launched from another thread | Independent work continues |
| Side | Parent context alongside the live thread | Only material the person chooses | Stops active Side work and preserves the record |
| Fork | History through the latest completed reply | A link to the independent fork | Fork continues |
| Branch from here | History through the chosen message | A link to the independent branch | Branch continues |
| Give this to another thread | A task with a brief and selected context | A result for the assigning turn | Stops attached work |

A harness's native helpers stay within its lifecycle. Super+Escape
stops all Agent work.

- **P22. Independent launch.** In the drawer, type `/launch` with an
  optional first message and choose a destination by name or folder.
  From a terminal use `crowbar-agent launch "My book" "Check the ending"`.
  When names coincide, choose the row by folder or use the ID from
  `crowbar-agent projects`. Only the person can choose another project.
  A verified main session can [launch](../../lever/README.md#launch-thread)
  in its own project or explicitly choose **No project**. Resolve explicit
  choices before destination preferences and Lever Settings. Retry a lost
  reply with the same request and key to recover one link. Keep the
  source's history, Shares and allowances with it.
- **P54. Fork.** Offer **Fork** in the thread menu and command palette.
  Open an independent thread in the same project, or without one if the
  source has none. Focus its empty message box and link to the reply it
  started from. If another turn is running, show which completed reply
  will be used and leave that turn running. Until there is a completed
  reply, explain why Fork is unavailable.
  **Branch from here** in a message's menu chooses the exact starting
  point. For both choices, keep the original draft intact. The person
  can choose a separate copy of the files before sending. Forking alone
  creates no Git branch and restores no files.
- **P25. Ask in Side.** Offer **Side**, `/side`, `/btw` and **Ask in Side**
  on selected text, including during a running turn and without a project.
  A selection stages a quote. Keep the original draft and turn untouched.
- **P26. Follow both.** Use Back in a narrow drawer. Show parent and
  Side beside each other when wide and add the list when all three fit.
  Switch among several Side threads without losing focus or reading position.
- **P27. The parent's access.** Start with the parent's harness, Model,
  folder, relevant context and current access, with the same approvals.
  Never let an attached Side have more access than its parent, even when
  the parent's access tightens during a Side turn or while its subagents
  work. Side gets its own mode back when the parent allows it. Side can
  read and message its parent and threads in its project when the person
  asks. It can't delegate or launch a thread. Never transfer shares or
  protected allowances. Independence keeps the access Side has.
  In a managed copy, both threads use the same files. Recheck the copy
  and the original folder’s limits on every turn. Making Side independent
  leaves it in that copy.
- **P28. Harness support.** Prefer native Side and fork support where the
  protocol supports the required behavior. Otherwise use a separate
  session with a bounded handoff and history on demand. Disclose missing
  context or capabilities. Leave the parent running throughout.
- **P29. Keep Side with its parent.** List Side threads in parent
  details. Discard an unused empty one on close. Preserve one containing
  work. **Add to conversation** stages selected material in the parent
  composer. **Make independent** promotes it into the ordinary list.
- **P49. Visibility.** The person can search Side threads. Exclude them
  from automatic Agent discovery, even by the parent. An explicit reference,
  a chosen project note or promotion makes the selected material available
  according to that choice.
- **P34. Ordinary language.** The Agent can find projects, start and
  manage independent threads and use project operations through the same
  underlying actions, within its authority. Show each launch in its
  destination without taking focus. Return a clickable thread link.

## Working on the same files

- **P15. Several folders.** A project has a primary folder and optional
  additional folders. Adding one leaves the person's filesystem and the
  repositories within it intact. Show the actual working folder.
- **P16. Recognition.** Associate existing and incoming threads with a
  known project when membership is clear, including terminal sessions
  in subfolders. Suggest repository roots. Keep unrelated directories
  out of the project list unless the person adds them.
- **P47. One owner.** A thread belongs to one project or none. Projects
  can share a folder. Ask when a match is ambiguous. Honor every applicable
  access restriction, including those on enclosing folders.
- **P21. Project folder or Separate copy.** Default to the project folder
  unless configured otherwise. Show concurrent work in that folder.
  Recommend a copy for likely overlap or alternatives. Show the choice
  before sending and the actual destination in the thread. Preserve the
  [defaults for delegated work](lever-plan.md#q53-to-q61-copies-integration-and-undo).
- **P32. Starting state.** A separate copy starts with current work
  including intended uncommitted edits. Show exclusions for sensitive
  or generated material. Where available, offer a clean revision, branch,
  latest remote default branch, existing copy or earlier recovery point.
  A [recovery start](../../lever/README.md#create-project-copy-project-copies-cancel-project-copy)
  uses the files saved before the chosen turn in that folder.
  Reveal worktree and branch details for Git. Support ordinary folders too.
- **P33. Bring work back.** Inspect changes, compare and try versions,
  then **Keep**, **Combine**, **Continue working** or **Discard**. Show
  conflicts before applying changes. Preserve intervening edits, a recovery
  point and every unique change until safely integrated or explicitly
  discarded. Support documents and images as well as code.
- **P51. Failed starts.** Keep the draft, identify the failed choice and
  offer retry or a deliberate alternative. Never silently change machines,
  folders, harnesses or permissions, or run in the original when a copy
  was requested.

## Managing projects

- **P36. Add project.** From the drawer, open a folder, create a folder,
  clone a Git repository or add a project from a paired machine when
  available. Show the destination before creating anything. Opening an
  existing folder leaves its contents alone. Rename, pin, reorder, focus
  and archive from the project menu.
- **P37. Projects in Lever Settings.** The menu opens the right project
  directly. Keep everyday work in the drawer, including notes, running
  actions, comparing copies and opening folders and terminals. Set
  defaults, harness and delegation restrictions, instructions, skills,
  tools, action definitions, copy policy, storage, cleanup, resource
  limits and machine associations in Settings. Show inherited values and
  any tighter limit. Both surfaces use the same Lever operations.
- **P23. Named actions.** The person can define actions or ask the
  Agent to prepare them. Run them from the project menu or by asking the
  Agent. Show the actual command and destination for trust decisions.
  Require explicit trust before automatic execution of supplied code.
  Show progress, output, failure and Stop in the drawer. The
  [Lever operations](../../lever/README.md#list-projects-and-update-project)
  cover definitions, [setup during a copy launch](../../lever/README.md#setup-during-launch) and the
  [run and Stop contract](../../lever/README.md#run-project-script-and-cancel-project-script).
- **P45. Everyday language.** Present **Open manuscript**, **Build PDF**
  or **Review changes** where useful to a writer. Offer **Run tests** or
  **Start server** where useful to a developer. Reveal commands and
  configuration on inspection.
- **P24. The desktop.** Open the project in Files or a terminal. Start a
  project thread from Files, Editor or Viewer. Send a file or selection to
  a chosen thread, or share a window under the existing rules. Reach the
  project from the launcher. Ask the Agent to open it and arrange relevant
  windows. Return to a thread's work from the drawer.
- **P30. Move to project.** Move an idle thread to a project or **No
  project**. Preserve its identity and history on a move. Explain the
  changes to location and guidance. Recheck access before continuing.
  Moving files is a separate operation.
- **P48. History at the destination.** Show how discoverability changes.
  **Move conversation** makes the history available under the destination's
  rules. **Start fresh there** leaves the original in place and brings only
  chosen material into a new thread. Neither transfers shares or allowances.
- **P31. A missing folder.** Preserve the project across renames, moves
  and disconnection. Offer **Locate folder**, **Try again** and **Change
  folder**. Keep saved work readable. Never recreate a lost folder on retry.
- **P40. Archive and restore.** Before archiving a project, show affected
  work, requests and schedules. Explain what will stop or be held and let
  the person cancel. Keep threads, notes, settings, files and copies.
  Restore visibility without restarting work. Removing a project from
  Lever never implicitly deletes files.
- **P41. Undo.** Offer immediate Undo for reversible moves, finishing,
  archiving, renaming, reordering and draft discard. Explain anything
  that cannot be reversed, including information already sent. Undo
  never replays commands or resumes interrupted work. Confirm irreversible
  deletion separately and name what it will remove.

## Paired machines

- **P42. One project, several machines.** Offer to associate matching
  repositories. Let the person link ordinary folders and correct mistaken
  associations. Show which machine owns each thread and let the person
  choose where to start. Linking folders does not synchronize files.
- **P43. Portable preferences.** Carry portable definitions, instructions,
  skills, preferred organization and reusable actions through the Agent's
  home. Resolve paths, harness availability, trust and permissions locally.
  Keep credentials separate. Threads and execution records stay on their
  owning machine. Explain a missing capability and offer a choice.

## Delivery standard

- **P46.** Deliver [seven usable outcomes](lever-project-issues.md).
  Review the design of each interaction before settling its implementation.
  Include the drawer, keyboard, accessibility and failure cases in the
  same delivery as the operation they exercise.
- **P53.** The first milestone includes starting several independent
  threads, returning to a draft, finding a request in folded work and
  recovering after restart. Apply the [desktop checks](lever-project-issues.md#evidence-for-each-delivery)
  to it from the outset. Later stages deepen that experience.
