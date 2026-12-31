# `crowbar-agent`

The person's way to the Agent from any terminal: foot, a console, or SSH. It is
the first client of [Lever](../README.md)'s person socket, and speaks
[its thread channel](../README.md#messages). Lever drives the harness and keeps
the record of every thread. The client only relays: it sends what the person
types, writes the answer on standard output as it comes, and shows acts and
status on standard error.

## Using it

```sh
crowbar-agent                          # talk with the Agent, a line at a time
crowbar-agent "<request>"              # one turn, and out
crowbar-agent --harness ID ["<req>"]   # start a thread on harness instance ID
crowbar-agent --list                   # list unarchived threads
crowbar-agent activity
crowbar-agent activity --stop THREAD [--confirm PREVIEW]
crowbar-agent decisions                # find decisions across projects
crowbar-agent projects                 # list project IDs, names and primary folders
crowbar-agent project PROJECT [--folder DIR] [--copy FROM | --use-copy ID]
              [--exclude PATH]... [--branch NAME] [--harness ID] [--model M]
              [--effort E] [--switch NAME=on|off]... [--mode MODE] [--key KEY] [MESSAGE]
crowbar-agent project PROJECT --status
crowbar-agent project PROJECT --goal-history GOAL
crowbar-agent project PROJECT --add-goal TEXT --from THREAD TURN
              [--done-when TEXT] [--stop-when TEXT] [--key 32HEX]
crowbar-agent project PROJECT --edit-goal GOAL --expect REV TEXT
              [--done-when TEXT] [--stop-when TEXT] [--key 32HEX]
crowbar-agent project PROJECT --correct-goal GOAL --expect REV TEXT
              [--done-when TEXT] [--stop-when TEXT] [--key 32HEX]
crowbar-agent project PROJECT --for-goal GOAL --expect REV [--delegate TARGET] [--key KEY] MESSAGE
crowbar-agent project PROJECT --stop-goal GOAL --expect REV [--key 32HEX]
crowbar-agent project PROJECT --resume-goal GOAL --expect REV [--key 32HEX]
crowbar-agent project PROJECT --finish-goal GOAL --expect REV [--key 32HEX]
crowbar-agent project PROJECT --reopen-goal GOAL --expect REV [--key 32HEX]
crowbar-agent notes PROJECT [--search WORDS] [--kind KIND]
                                       # print a project's notes as Markdown
crowbar-agent notes PROJECT add KIND [--source S] TEXT
crowbar-agent notes PROJECT edit NOTE --expect REV [--kind KIND] [--source S|--no-source] [TEXT]
crowbar-agent notes PROJECT forget NOTE --expect REV
crowbar-agent files-before THREAD TURN [--file PATH [--line LINE]]
crowbar-agent files-before PARENT --task TASK
crowbar-agent files-before PARENT --group GROUP
crowbar-agent files-before THREAD --all-turns
              [--undo RESTORE] [--restore PREVIEW]
crowbar-agent copies PROJECT [--folder DIR]
                                       # show copies, threads, disk use and unique work
crowbar-agent integrate PROJECT COPY [COPY]... [--for-goal GOAL --expect N]
              [--keep CHANGE]... [--apply PREVIEW]
crowbar-agent integrations PROJECT [--before POINT]
crowbar-agent integration PROJECT POINT [--for-goal GOAL --expect N]
              [--recover PREVIEW | --check SCRIPT --revision REV]
crowbar-agent remove-copy PROJECT COPY
crowbar-agent remove-copy --group GROUP
crowbar-agent launch PROJECT|--no-project [--folder DIR]
              [--copy current|last-commit|remote-default|branch=NAME|commit=SHA|before=THREAD:TURN|none]
              [--exclude PATH]... [--branch NAME] [--use-copy ID]
              [--harness ID] [--model M]
              [--effort E] [--switch NAME=on|off]... [--mode MODE]
              [--title TITLE] [--key KEY] [MESSAGE]
crowbar-agent --archive ID             # hide a thread, retaining its record
crowbar-agent --delete ID              # delete a stopped thread and its session
crowbar-agent --resume ID [--harness H]
                                       # go on with a thread, optionally moving it to harness H
crowbar-agent --resume ID [--harness H] [--model M] "<request>"
                                       # one more turn of it, and out
crowbar-agent --resume ID [--harness H] --model M
                                       # set a thread's Model, or move it to harness H
crowbar-agent --model M "<request>"    # start a thread with Model M
crowbar-agent --resume ID --effort E   # set a thread's effort
crowbar-agent --resume ID --switch NAME=on|off
                                       # turn a switch of a thread's Model on or off
crowbar-agent --resume ID --mode MODE  # set a thread's mode
crowbar-agent --mode MODE "<request>"  # start a thread in a mode
crowbar-agent --resume ID --answer R A # answer a thread's request R with A
crowbar-agent --resume ID --unqueue Q  # take back message Q that waits in a thread
crowbar-agent --resume ID (--project N [--place DIR] | --path DIR)
                                       # make a thread a project in ~/Projects/N or DIR
crowbar-agent --stop ID                # stop a thread and its attached work
crowbar-agent subagent THREAD ID
crowbar-agent stop-subagent THREAD ID RUN
crowbar-agent steer-subagent THREAD ID RUN MESSAGE
crowbar-agent stop-command THREAD ACT
crowbar-agent home --help              # manage personal instructions and skills
crowbar-agent harnesses                # list harness instances and their state
crowbar-agent harnesses check [ID]     # re-probe harness instance state
crowbar-agent harnesses add ID KIND PROGRAM [--name N] [--accent #RRGGBB]
              [--config-dir DIR] [--arg A]... [--env K=V]... [--off]
crowbar-agent harnesses set ID [--name N] [--accent #RRGGBB] [--on|--off]
              [--program P] [--config-dir DIR|--clear-config-dir]
              [--arg A]... [--env K=V]... [--unset-env K]...
crowbar-agent harnesses remove ID      # remove a custom harness instance
crowbar-agent harnesses reset ID       # reset a built-in harness instance
crowbar-agent modes [--harness ID]     # list access choices for this folder
crowbar-agent models [--harness ID]    # list the Models a harness offers
crowbar-agent tasks THREAD             # list a thread’s assignments and its parent
crowbar-agent pause-group PARENT GROUP
crowbar-agent resume-group PARENT GROUP
crowbar-agent stop-group PARENT GROUP
crowbar-agent promote THREAD           # make a child or Side independent
crowbar-agent targets THREAD [--harness ID]
                                       # show who can take a task and the access each
                                       # would have
crowbar-agent delegate THREAD TURN --harness ID --model MODEL --effort LEVEL
              [--key KEY] [--role NAME] [--purpose TEXT] [--access ACCESS] [--child ID [--messages on|off]]
              [--copy current|last-commit|remote-default|branch=NAME|commit=SHA|before=THREAD:TURN|none]
              [--exclude PATH]... [--branch NAME] [--compare-with COMMIT]
              [--context TEXT] [--file PATH]... [--done-when TEXT]
              [--stop-when TEXT] [--deadline UTC] BRIEF
                                       # ACCESS is parent, files-only, commands or
                                       # commands-with-scratch
crowbar-agent alternatives THREAD TURN --harness ID --model MODEL --effort LEVEL
              [--key KEY] [--copy FROM] [--exclude PATH]... BRIEF BRIEF [BRIEF]
crowbar-agent versions THREAD GROUP
crowbar-agent versions THREAD GROUP --review DIGEST (--choose TASK ... | --clear)
crowbar-agent efforts [--harness ID] M # list the effort levels of Model M
crowbar-agent switches [--harness ID] M
                                       # list the switches of Model M and what they cost
crowbar-agent commands [--harness ID]  # list the commands and skills an instance offers
crowbar-agent commands --resume ID     # list this thread’s controls and reported usage
crowbar-agent waits                    # list what the threads wait on
crowbar-agent end-wait W               # end wait W
crowbar-agent free-models [--harness ID] [on|off]
                                       # show or switch OpenCode's free hosted Models
crowbar-agent default-mode [ask-first|auto|full-access]      # show or set the mode new threads start in
crowbar-agent default-start [--harness ID] [--model M] [--effort E]
              [--switch NAME=on|off]... [--mode MODE] [--clear]
                                       # show or set how new threads start
crowbar-agent login [--harness ID]       # sign in to a harness instance in the terminal
crowbar-agent retry THREAD             # send an unanswered message again
crowbar-agent retry THREAD --at-reset  # send once at the reported account reset
crowbar-agent retry THREAD --harness ID [--model M]
                                       # confirm a move and send there
crowbar-agent status                   # Lever's status, what works, and what waits
crowbar-agent capability-status [--json]
crowbar-agent generate-image [--reference PATH]... [--aspect-ratio R]
              [--size S] [--output PATH] [--provider ID] [--model M]
              [--json] "<prompt>"
```

- **Starting in a folder.** Run `crowbar-agent "List the files"` from
  the folder where the Agent should work. At home the thread has **No
  project**. Inside a saved project, Lever recognizes the project and
  keeps the exact working folder, including a subfolder. If several
  projects match, choose one in the drawer. If the client cannot read
  the current path, choose an available folder and try again.
  `--resume ID` continues in the thread's saved folder. The `--project`
  and `--path` options with `--resume` move an existing thread.
- **The project conversation.** Run `crowbar-agent project "My book"`
  from any directory. It shows the conversation you open by name in the
  drawer or launcher and takes a line at a time. For one streamed answer,
  run `crowbar-agent project "My book" "Check the index"`. Pass `--`
  before a message beginning with a dash. If names match more than one
  project, compare the printed folders and use the intended ID. The ID
  also works after a rename.

  Before the first message, leaving with Ctrl+D creates no thread and
  runs no Model. Check the working folder or separate copy and access
  on standard error. If you see **Harness settings** in the line editor,
  type your message and press Enter to check access in this folder.
  Review the access shown. The message stays unsent until you enter
  `/resend` or write a replacement. If access changes in the drawer, the
  terminal shows the change and holds your next message for review.
  If Lever refuses the first message because starting choices changed,
  the terminal checks the project and Lever Settings again. Review the
  access and enter `/resend` to try the same message in the same folder
  or copy.
  With a message on the command line, the terminal checks and prints
  the access before sending in one step. Use `--mode` to choose it.
  The first send accepts the folder, copy and harness
  choices below and uses the project's starting preferences and Lever
  Settings for the rest. Preparing a copy for a conversation runs no
  setup actions. Later messages keep the thread's location and choices
  unless you choose another harness, Model, effort, switch or mode.
  If switching harnesses would change the access shown, reopen the
  project with the printed key and choose access with `--mode`. When
  the terminal shows a new access level and offers `/resend`, review
  the new level before using it.
  To work elsewhere, use `launch` for an independent thread.

  Each send prints a retry key. If the reply is lost, use the printed
  project ID and `--key KEY` with that same message. Include the original
  options only for the first message of the session. When the terminal
  prints `--use-copy ID`, use it in place of `--folder`, `--copy`, `--branch`
  and `--exclude`. This returns to the prepared copy even if you replaced
  the message while reviewing access. For a later line in the project
  folder, use `crowbar-agent project ID --key KEY "the later line"`.
  In a copy, include the printed `--use-copy ID` as well. The project ID keeps
  the destination clear even if the name changes. Lever returns the saved
  thread when it already accepted that message. If the conversation
  moved within the project, include the message on the command line
  with the printed key and copy ID. This only checks for the receipt.
  A new key cannot send the message to the other folder.
  If a different harness
  needs an access choice, the same key and message still recover the
  receipt. New work waits for your choice. Use a fresh key for a
  different message or to send one you took back or stopped while queued.
  In the line editor, `/resend` tries the last unsent message again.
  `/retry` is for a turn that started and went unanswered. It uses the
  conversation's current access. If that differs from `--mode`, review
  the access shown and enter `/retry` again. Your next new message still
  uses the access you chose with `--mode`.

  Concurrent first messages with compatible choices go to one thread
  in the order Lever accepts them. If another client chose a different
  folder or access, reopen the project to check the destination. Restore
  archived work in the drawer first. If the conversation is archived or
  its working folder changes, the open terminal leaves the conversation.
  Lever checks the folder or copy you saw on each send and retry, even
  when the conversation moves within the project. Open the project
  again to check its destination. A temporary folder check error leaves
  the terminal open. Use `/resend` for an unsent message or repeat
  `/retry` for an unanswered turn. Deleting the thread or moving it to
  another project leaves the next conversation empty.
  A fresh key starts it on the next send.
- **Project goals.** Run `crowbar-agent project "My book" --status`.
  It prints the project and conversation IDs, whether the conversation
  is idle, the opening message of the latest turn you started and
  one row per goal. Steering during the turn leaves
  that opening message unchanged. Each goal includes its ID, revision, source link and who last changed
  it. Reading starts no work, even if the project has no conversation.
  Use the ID for projects with the same name.

  Decisions come first, followed by results to review, work underway,
  waits, finished goals and stopped goals. Within a group, the oldest
  goal comes first. Read the next step and the latest saved result,
  including the revision it came from. A request names its thread,
  turn, kind and ID. Answer it in the drawer. Task, group, copy, wait
  and test command IDs appear when available. Follow the message links
  to check the source. A command finishing does not establish that
  the work meets your goal. Repeat `--status` for a fresh read.

  **Project delegates** counts running and waiting assignments across
  all parents. It shows the project limit and whether the project or
  the default in Lever Settings sets it. Estimated cost is unknown.
  Look above the goals for other work and under each goal for its tasks,
  the revision that gave them and any reason for waiting. The summary
  says how many waiting tasks still hold a place, for example while
  Lever waits for another machine to confirm a start. Queue positions
  put ready tasks in order across the project. A refusal has no place
  in line. You can send a message even when every place is taken.
  **Your latest message** links a later instruction for this goal.
  **Answered request** links a decision. **Evidence** marks a file
  observed by Lever or a note the Agent read. **Stale** means the
  file metadata or note revision changed. **Unavailable** means the
  file, note or source message can no longer be checked. Follow the
  turn link to review the original work before relying on it.

  To move the project conversation, use `crowbar-agent --resume THREAD
  --harness INSTANCE --model MODEL`, choose the same access and send a
  message. The receiving harness must confirm its Model, access and
  main session. If the check fails, choose a compatible harness or
  select the original instance to cancel.

  You can also ask in the project conversation. With a harness that
  can verify the main session, the Agent can answer a question there,
  record several goals from one message and give work to separate
  threads. Status links each goal and its recent messages and
  assignments. Check the harness, access and folder or copy. A goal
  can stay open even when nothing has started.

  Suppose your message in turn 3 asked for two things. Use the thread ID
  and turn number you read in the status. The IDs here are examples.

  ```sh
  crowbar-agent project "My book" --add-goal "Check references" --from t-01a2b3c4d5e6 3
  crowbar-agent project "My book" --add-goal "Compare endings" --from t-01a2b3c4d5e6 3 \
      --done-when "Two endings to try" --stop-when "Before changing the original"
  crowbar-agent project "My book" --correct-goal g-01a2b3c4d5e6 --expect 1 "Keep the second ending"
  crowbar-agent project "My book" --goal-history g-01a2b3c4d5e6
  ```

  Use the goal ID you received for the result you want to change.
  `--expect` takes the revision you read. If someone saved another
  revision, read it before editing. Omit a condition to keep it or
  pass `""` to clear it. History shows every retained revision in order.
  Use `--edit-goal` for wording changes that keep work running.
  `--correct-goal` replaces the instructions, asks earlier work on
  that goal to stop and drops obsolete queued messages. Check the
  destinations marked for review before sending a fresh brief. If
  work went to the wrong goal, select the intended one for the new
  message. The correction itself sends nothing.

  In `--status` and `--goal-history GOAL`, **Waiting** names what can
  start another turn. **Pending** means the result is ready or its
  turn is running. Read the reason for **Blocked** or **Held** before
  trying again. Follow **Return** for the Agent's answer. Compare
  **Observed** with the current file in the indicated folder or copy.
  A return leaves the goal open. Use `crowbar-agent waits` and
  `crowbar-agent tasks THREAD` to inspect outstanding work.
  If Lever cannot verify a project note used for a wait, it hides
  the plan and holds the return. Check the source before setting
  another wait.

  When the conversation and its attached work are idle,
  `--finish-goal` marks it finished and `--reopen-goal` opens it again.
  Neither sends a message. These commands leave your draft and
  [project notes](../README.md#project-notes) alone.

  To do work for one open goal, send a message with `--for-goal`.
  Check the folder and access. The whole turn and its attached tasks
  belong to that goal. A busy conversation gives the message its own
  turn. Add `--delegate TARGET` before the message to keep a specific
  choice from `crowbar-agent targets THREAD`. Without `--for-goal` the turn
  stays separate and the Agent can assign work to different goals.
  For example, use the current ID and revision from `--status` in
  each command.

  ```sh
  crowbar-agent project "My book" --for-goal g-01a2b3c4d5e6 --expect 2 "Check chapter two"
  crowbar-agent project "My book" --status
  crowbar-agent project "My book" --stop-goal g-01a2b3c4d5e6 --expect 2
  crowbar-agent project "My book" --resume-goal g-01a2b3c4d5e6 --expect 3
  ```

  Status shows each goal's Stop scope. Stop drops that goal's queued
  messages, holds waits and reports and asks the attached work to stop.
  Other goals, independent threads and jobs scheduled in the Claude
  Code session keep going. Status says when the session has jobs.
  Ctrl-C during a turn stops the thread. It drops queued messages
  for every goal in that thread, holds its waits and ends its scheduled
  jobs. The goals stay open. Use the printed `--stop-goal` command
  in another terminal to stop just the chosen goal. Check what already
  took effect before you send another message. Resume opens a new
  revision and starts nothing. Earlier waits and reports stay held.
  To work on it again, send a fresh message for the new revision.

  Work on another machine may still be running. If Stop is pending,
  the receipt and `--status` name each local thread to check. Run
  `crowbar-agent tasks THREAD` for each one. Keep handoffs open for
  the Agent’s tasks. Otherwise use `fleet sync` on each task marked
  “Stop requested” to send Stop and check the outcome.
  Resume leaves these requests in place.

  To check a lost reply to a message, repeat the same send with its
  printed `--key` before the message.

  A change prints a retry key on standard error before saving. If the
  reply is lost, repeat the same change with the same `--key` and
  project ID. The receipt describes the original save. Use `--status`
  for the latest wording. Use a fresh key for a different change.
- **[Activity](../README.md#inspect-activity).** Run `crowbar-agent activity`
  to inspect projects, threads and their processes. Use a thread's printed
  `--resume` command to open its record. Run `crowbar-agent activity --stop
  THREAD` to review what Stop will affect. Only the printed confirmation
  command asks Lever to stop that work. A change of scope requires a fresh
  preview. For a paired task, check whether the assignment is unsent
  or needs the other machine to confirm Stop. `crowbar-agent tasks THREAD`
  shows the latest outcome.
- **Decisions across projects.** Run [`crowbar-agent decisions`](../README.md#decisions)
  from any folder. It lists each decision under its project and goal,
  when known. The ID, thread, turn and reason distinguish requests even
  when two goals have the same name. A hidden project keeps its ID and
  says **Project unavailable**. Reading the list starts no Model and
  answers nothing.

  For **Waiting for an answer**, follow the printed `--resume THREAD`
  command to the request in its own thread. Share cards need the Agent
  drawer (`Ctrl+Shift+L`). An ask to act as root needs the desktop.
  **Recovery needed** means work stopped early or a task needs help
  starting. **Ready for review** means results wait for your decision.
  Use the listed `crowbar-agent tasks THREAD` command to check the group
  before you act. A repeat can run an action or incur a charge again.
  A reply to the project cannot approve a delegate's request.
- **Project notes.** `crowbar-agent notes "My book"` prints all the
  [notes](../README.md#project-notes) of a project as Markdown, newest
  first, with each note's ID and revision. `--search` finds notes that have
  every word and `--kind` takes `decision`, `fact`, `question` or
  `reference`. `edit` changes only what you give. It and `forget` need the
  revision you read with `--expect`, so a change made elsewhere is shown
  to you and never overwritten. When the Agent suggests a note, its whole
  text and source are printed before you answer `yes` or `no`. Change one
  in the drawer, or with `edit` after you keep it. The commands work with no harness signed
  in and no network. Forgetting leaves the thread a note came from as it is.
- **Starting independent work.** From any folder, run
  `crowbar-agent launch "My book" "Check the ending"`. Use a unique
  project name or ID. If two names match, use `crowbar-agent projects`
  to check the folders and repeat with the intended ID. Use
  `launch --no-project` to start at home. Omit the message for an idle
  thread. Put `--` before a message that begins with a dash.
  [Lever](../README.md#launch-thread) checks explicit choices first,
  then the destination's preferences and Lever Settings.
  The command prints the thread link on standard output and exits.
  Standard error shows the retry key, working folder, choices and
  `--resume` command. If the connection drops, repeat the same launch
  with the printed `--key KEY` to recover its link, even if the project has
  since changed where it starts work. A new key starts
  separate work. No answer returns to another thread automatically.
- **Project folder or separate copy.** `launch` works in the project's
  primary folder unless the project starts work in copies. Before it sends,
  it prints the real folder and which other threads
  [work there now](../README.md#check-work-folder), with the files Lever
  knows of. Lever can't tell which files a command will change. Use
  `--folder DIR` for another of the project's folders. A project that starts
  work in copies then copies that folder. The same choices apply to the
  first message in `project`. A plain `crowbar-agent "List the files"`
  works in the folder you are in.

  ```sh
  crowbar-agent copies Book
  crowbar-agent launch Book --copy current --exclude notes/private "Try a shorter ending"
  crowbar-agent launch Book --copy before=t-book:3 "Try another ending from this draft"
  ```

  `--copy current` starts from the files as they are, with edits that are
  not committed. In a Git folder `last-commit`, `commit=SHA`, `branch=NAME`
  and `remote-default` give a clean copy, and `--branch NAME` names its new
  branch. Lever doesn't fetch. The copy is made first. Its folder and what it
  leaves out are printed, and then the message goes. `--use-copy ID` continues
  in a copy that `copies` shows as available, even while the project's primary
  folder is missing. `--copy none` works in the folder itself when a project
  starts in copies.

  `copies` lists the recovery points for that folder. Use
  `--copy before=THREAD:TURN` for the files saved before a turn, even
  after a restart. Sensitive and generated names, links and Git history
  stay out. The copy keeps saved edits, including work deleted since.
  Later edits stay in the original. If the point is incomplete or
  unavailable, choose another start.

  If the copy can't be made, or you press Ctrl-C meanwhile, nothing is sent
  and nothing runs in the original. If the launch is refused afterwards, the
  copy is kept. Repeat the command with the printed `--key` to use the same
  copy. A project with actions that
  [run in a new copy](../README.md#setup-during-launch) has them reviewed
  before the message goes. Use `--copy none` or a copy from `copies` to
  start without them.
- **[Undo selected changes](../README.md#preview-recovery-point-and-restore-recovery-point).**
  Run `crowbar-agent files-before THREAD 3` to review a turn. Add
  `--file 'chapter one.txt'` to choose one path. If the file has several
  edits, add `--line` with a starting line shown in the file preview.
  Use `--all-turns` in place of the number to review a thread.
  For assigned work, get the IDs with `crowbar-agent tasks PARENT` and
  use `crowbar-agent files-before PARENT --task TASK` or
  `crowbar-agent files-before PARENT --group GROUP`.

  Read the folder names, files, conflicts and tool effects. Work in a
  separate copy goes back there. Other files, messages and outside effects
  stay. Stop here to cancel. To confirm, run the printed command with
  `--restore PREVIEW`. A stale preview makes no changes and prints the
  current choices. A whole turn alone allows `--include FILE` for an
  uncertain author or an interrupted turn. Edits that overlap later ones
  stay in place.

  After a restore, follow the printed command with `--undo RESTORE` to
  review taking it back. This needs its own confirmation. After an
  interruption, review the same selection to see what went back, what
  remains and the saved restore.
- <a id="keeping-changes-from-copies"></a>**Keeping changes from copies.**
  Find the copy IDs with `crowbar-agent copies Book`. Compare one to three
  copies made from the same folder. The commands below use example IDs.
  Substitute the change IDs, digests, point and revision Lever prints.

  ```sh
  crowbar-agent integrate Book c-one c-two
  crowbar-agent integrate Book c-one c-two --keep FIRST --keep SECOND
  crowbar-agent integrate Book c-one c-two --keep FIRST --keep SECOND --apply PREVIEW
  crowbar-agent integrations Book
  crowbar-agent integration Book POINT
  crowbar-agent integration Book POINT --check tests --revision REV
  crowbar-agent integration Book POINT --recover RECOVERY
  ```

  Inspect the combined edit and destination before applying. Leave off
  `--apply` to stop at the preview. A conflict or a changed file needs a
  fresh comparison. Use `integrations` after a lost connection and open
  the saved point before trying again. A check is a separate command in
  the original folder. Review its command first. Reopen the point for its
  outcome and a fresh recovery preview. Review it before using
  `--recover`. Recovery can keep a separate later edit to a document,
  even after Editor replaces the file on save. If the file changes again
  after the preview, reopen the point. Overlapping edits block recovery.

  For a goal, get its ID and revision from `project Book --status`.
  Keep the goal on each selection step. For example, choose a chapter
  from one copy and a cover from another.

  ```sh
  crowbar-agent integrate Book c-one c-two --for-goal GOAL --expect 2
  crowbar-agent integrate Book c-one c-two --for-goal GOAL --expect 2 --keep CHAPTER --keep COVER
  crowbar-agent integrate Book c-one c-two --for-goal GOAL --expect 2 --keep CHAPTER --keep COVER --apply PREVIEW
  crowbar-agent integration Book POINT
  crowbar-agent integration Book POINT --for-goal GOAL --expect 2 --check proof --revision REV
  crowbar-agent project Book --status
  ```

  **Proposed in copies** leaves the original in place. **Applied**
  identifies the files brought back. **Verified in project** means the
  named command passed against the current destination for this open
  revision. Read the command first and judge what it covers. A change
  to the goal needs a fresh check for the new revision. Use the same
  point if the selected files are still current. After interruption
  inspect that point before deciding what remains. No check finishes
  the goal or authorizes a push, pull request, merge, publication or
  deletion.

  When you apply selections separately, `project Book --status` names
  copies used by other applied or interrupted selections. **Proposed in
  copy** includes edits left out of a selection, recovered edits and
  later work in that copy. A final answer without edits can still
  follow changes by the same child or a helper. A complete comparison
  showing no changes for the whole assignment adds no proposal.
  If Lever can't account for every edit, compare the copy
  again. Check earlier tasks in the conversation or older selections
  in project history when the status lists only recent work.

  An edit also needs its original folder. Switching Git branches can
  remove and recreate it. If it moved, set any replacement aside safely,
  put the original back and reopen the point. If the original is gone,
  save your work and use the selected edits, the copy or Git history to
  reverse just those edits by hand.

  If the selection added a file, recovery leaves a replacement alone
  even when its contents match. An addition you already removed needs
  no deletion. For a selected deletion, Lever can recreate missing
  folders with their saved permissions or use a compatible empty parent
  you recreated, keeping its permissions. Unrelated entries that appear
  before a write stop recovery. An older point without folder modes can
  recreate missing folders privately under the project root or a
  compatible empty subfolder you own.

  Two points that deleted files from the same folder can share a folder
  Lever recreated and verified for recovery. A check still needs the
  original. Reopening a point after an interruption clears only verified
  empty folders Lever made for canceled writes. If a replacement blocks
  recovery of a completed deletion, or a stop left an unverified private
  folder, set that folder aside with all its contents. Reopen the point
  with the folder absent to restore the file and saved permissions.
  Compare before bringing your work back, keeping both versions if they
  differ.

  **Left for review** lists paths Lever can’t verify. Use the preview
  for the other files. If a folder moved during a swap, return it and
  reopen the same point. Reviewing a completed application while a
  folder is away keeps its outcome and any running check’s final result.
  A check cannot confirm the project if the selected files are still
  unavailable when it finishes or file coverage is incomplete.
  **No files changed** needs no recovery. The
  [same operation](../README.md#integrate-copies) is available in the
  drawer. The terminal needs no display.
- **Removing finished copies.** `crowbar-agent copies Book` shows each
  copy’s ID, thread, group, disk use and any unique files or commits. Use
  `--folder DIR` to see copies of just that project folder. To remove one,
  run `crowbar-agent remove-copy Book COPY` with its ID. For all the copies
  of one group, run `crowbar-agent remove-copy --group GROUP`.

  Review the list. Type `yes` to confirm. If any copy holds unique work,
  Lever names it and asks again before discarding it. Any other answer or
  end of input keeps the whole group. Stop a turn or command or finish a
  waiting task before removing the copy it needs. The same command can
  clear a missing folder. You can still read a thread whose copy was
  removed. Start a new thread in the project to continue.

  **Lever Settings → General → Project copies** shows total disk use.
  To remove fully integrated copies after a delay, choose
  [how long to keep them](../README.md#copy-storage-set-copy-retention).
  The default is **Forever**.
- **Starting choices.** When exactly one project matches, a fresh thread
  uses its [saved choices](../README.md#set-project-start) before the
  defaults in Lever Settings. Explicit `--harness`, `--model` and
  `--mode` choices take priority. The client checks Models and any
  project effort in its actual working folder. If a choice is unavailable,
  select another or reset it in **Lever Settings → Projects**. If multiple
  projects match, none supplies starting choices.
- **Harness instances.** `crowbar-agent harnesses` lists every configured
  harness instance with its kind, state (`off`, `not-installed`, `checking-sign-in`,
  `sign-in-unknown`, `not-signed-in`, `signed-in`, `ready`, `locked`, or `unsupported-version`), and
  version. While Lever checks sign-in, wait a moment and ask again.
  If the check ends with `sign-in-unknown`, Lever got no answer.
  Run `crowbar-agent harnesses check [ID]` to try again.
  `--harness ID` starts a new thread on that named instance, moves an idle
  existing thread when paired with `--resume ID` (with `--model M` or a
  request), or queries `models`, `modes`, `efforts`, `commands`, or `free-models` for
  it. `harnesses add`,
  `set`, `remove`, `reset`, and `check` edit or re-probe instances through
  Lever, and `default-start` shows or sets how new threads begin.
- **Choosing Models before the first turn.** Until the person chooses, Lever
  starts OpenCode with its free hosted Models switched off, and a message with
  no signed-in provider is refused with the reason. Running `crowbar-agent`
  interactively on an OpenCode instance with no Models available and free
  hosted Models off offers to enable them or sign in to a provider. Both
  choices apply to that instance. If its settings change at the prompt,
  run the command again. `crowbar-agent free-models --harness ID on|off`
  changes that choice later. For another harness, an empty list points to
  its own sign-in command or to Lever Settings.
- **Sign-in stays with the harness.** `crowbar-agent login [--harness ID]` runs
  the chosen harness instance's own sign-in command (OpenCode, Claude Code,
  Codex or Antigravity)
  with that instance's config folder directly in the terminal, then asks Lever
  to re-check instances and refresh Models. Lever holds no credential and relays
  none.
- **Listing and selecting Models.** `crowbar-agent models` lists the Models the
  harness offers in the current folder, marking the default. Hidden Models
  stay out of the list. A saved project Model or an explicit `--model`
  choice can still use one if the folder offers it. An explicit choice
  takes priority even when every Model is hidden. In that case, the
  list command succeeds with an empty list and explains how to show Models.
  Without a choice, the terminal gives the same guidance before sending.
  `models` and `modes` label a project default **This project**.
  A project mode that would widen access in this folder gets a warning
  and no default marker.
  `--model M` sets a thread's Model (alone
  with `--resume ID`, or alongside a message).
- **[Tasks](../README.md#tasks).** `crowbar-agent tasks THREAD` lists the
  assignments given by a thread and shows who gave it work. When the
  parent names a group or a task, the label precedes its ID. After its state
  each task says what its child can do: the mode of a child with its parent's
  access, such as **Ask first**, or its limit, such as **Read-only commands**.
  A child that can write also shows where it works: `project folder`,
  `parent’s copy` or `own copy`. An own copy has its path and branch below, and the
  reason if Lever chose it. Once the thread that the parent’s copy was made for is
  archived or deleted, no place is shown for others that work there.
  Under it `tasks` names the [files that changed](../README.md#files-that-changed)
  while the child worked. If it names all of them and they are in its own copy,
  it says `This task changed its copy. See Saved results for the project.` once the task has ended.
  While you follow the parent, the terminal shows a `[task]` line on standard error with the parent turn number for
  each assignment and when its status changes. The changed files come with the
  line that says the task ended. These lines name an own copy and leave the other
  places out. When a start fails before its prompt
  is sent and Lever tries again, the line says `Trying again, attempt 2 of 3`
  with the reason below. It then says `Attempt 2 of 3` while that attempt
  runs and `Finished on attempt 2` if it succeeds. After the last attempt,
  the failure is followed by `Tried 3 times. No prompt was sent.` A child that
  gave work to others adds `2 delegates working`, or `Waiting for 2 delegates`
  once its turn has ended and it waits for their results. With only tasks left that
  have yet to start, it says `Waiting for 1 task to start`. The command that lists
  them is below its line. A task that
  [comes after others](../README.md#starting-after-other-tasks) says
  `waiting to start · Waits for “Check the API”`. When only you can let it go on,
  it says how, such as `Ready to start. Unlock the keyring to go on.` If it can never start, it says
  `not started` with the reason below. When all project places are taken,
  `tasks` shows **Waiting for a place in this project** and the limit.
  Use the printed `crowbar-agent withdraw-task THREAD TASK` command to stop
  just that task before it starts. This also works for one that waits for
  other tasks. Use `--resume ID` on the
  child to see the parent link and read the child's answer. Both
  `tasks CHILD` and `--resume CHILD` show the child's current
  [overlapping edits](../README.md#overlapping-edits). While following the
  child, including with `--resume CHILD "Keep going"` or `retry CHILD`, the
  terminal writes changed warnings to standard error and says
  **No current overlap warnings.** when the last one clears. Warnings
  stay hidden while the parent is archived, even if you reopen the
  child. Restoring the parent brings back its current warnings. The parent’s
  conversation and requests stay in its own thread.
  Ctrl-C while `--resume CHILD` is still reading the assignment exits
  with status 130 and leaves the child running. Once Lever accepts a
  message, Ctrl-C can stop that turn or take back a message waiting for
  its own turn, even while the terminal checks for warnings. If that
  check was interrupted, the terminal checks again after Stop finishes.
  A second Ctrl-C returns to the prompt without waiting. New warnings
  still arrive there. If no update arrives, the terminal checks again
  when you send your next message. Use
  `--stop CHILD` to stop that thread and the work it gave out, or
  `--stop PARENT` to stop the parent and all its attached work, even if the
  parent is idle.
- **[Pause a group](../README.md#pause-group-and-resume-group).** Run
  `crowbar-agent tasks PARENT` and use the printed
  `crowbar-agent pause-group PARENT GROUP` command. New starts and reports
  wait. Check the list again to see which operations are finishing and
  which turns can’t pause. A task that ended can still show **Answer on
  the desktop** or **Finishing an operation** beside its outcome.
  Other groups keep working. Use
  `crowbar-agent resume-group PARENT GROUP` to check access and release
  the group. Answer pending requests in the child. Interrupted work stays
  available for recovery. Use `crowbar-agent stop-group PARENT GROUP` to
  stop attached work and cancel the report, even while paused.
- **[Side](../README.md#ask-side).** Ask in the drawer. `crowbar-agent --list`
  shows the parent and marks a shared copy. `crowbar-agent --resume ID`
  shows the working folder and lets you follow up in the same copy.
  `--stop ID` stops that Side. Stopping the parent stops attached Sides too.
  Run `crowbar-agent promote ID`, check the parent and folder, then type
  `yes` to make Side independent. It keeps its folder and access limits.
  Edits still affect both threads. A removed copy leaves readable history.
- **[Make a thread independent](../README.md#promote).** Run
  `crowbar-agent promote CHILD` with the child ID from `tasks`. Check the
  source and type `yes` to confirm. Any other answer or Ctrl-D cancels.
  A child with its parent's access keeps the access it has, unless Lever
  [can't compare its mode with the parent's or keep to both](../README.md#access-of-a-delegate).
  In that case it asks first, and a Codex child only reads, until you pick
  another mode. A read-only child stays read-only. The question says which applies.
  The threads it gave work to go with it.
  Use `--stop CHILD` to stop the branch. `--stop PARENT` can still
  prevent a pending return to that parent. It leaves the branch running.
  The original task keeps its answer. `tasks` shows the source and marks
  the child independent. `--list` marks it independent too.
- **Who can take a task.** `crowbar-agent targets THREAD` shows the thread's
  mode, when the Agent may delegate, the free places when known and each
  harness with the access a child there would have. If that is less than the
  thread has, the reason is below it. A harness that can't take a task says why.
  If its Models have not been read in the thread's folder yet, the line names
  the `crowbar-agent models` command that reads them.
  The Models and efforts follow, and what to pass to `--access` for less. Add
  `--harness ID` to check one instance. In a child, or while delegates work or wait
  to start, a line says how many places are taken under the originating thread and
  which level this is. The project line shows how many delegates are working
  out of its limit and how many tasks are waiting across its threads. If a
  child could change files, a line says whether it can have
  [its own copy](#a-task-in-its-own-copy), and why not. In a thread that works in a
  copy, the next line names the project folder that holds the commits for
  `--compare-with`.
  This [query](../README.md#delegate-targets) starts no work.

  ```
  $ crowbar-agent targets t-example
  t-example · Ask first
  Delegation · Whenever useful
  2 of 3 places free
  1 of 8 places taken under t-example · level 0 of 3
  Own copy · Use --copy current for a child that can change files
  claude-code  Claude Code · Ask first · the parent’s access
    Can change files and run commands with network access. The harness can contact its provider.
    opus  low, medium, high
    To ask for less, use --access files-only or commands-with-scratch
  codex  Codex · Read-only commands
    Lever can’t match this harness to the parent’s access, so this delegate can only read.
    Can read files and run commands offline. The project stays read-only. The harness can contact its provider.
    gpt-5.5  low, high
    Give it a task with --access commands
  ```
- **[Give a task](../README.md#delegate).** The brief says what the work is: a
  question, a review, a change or a check. Choose an existing turn and a
  harness, Model and effort from `targets`. Use the exact IDs from your list.
  Add `--role reviewer` to supply saved instructions for this assignment.
  `targets` lists applicable roles and their sources for each harness,
  [named teams](../README.md#named-teams) and the teammates this parent
  can resume. To give work to the whole team, use the drawer or ask the
  Agent by name. A role cannot change the Model or grant access. `tasks`
  shows where it came from and whether Lever can confirm delivery. Actual
  use stays unknown.
  For example, to have a retry count saved and tested on turn 2,

  ```sh
  crowbar-agent targets t-example
  crowbar-agent delegate t-example 2 --harness codex --model gpt-5.5 --effort high \
    --done-when 'The recovery test passes.' 'Save the retry count with the job and add a test.'
  crowbar-agent tasks t-example
  ```

  The child has [the parent's access](../README.md#access-of-a-delegate)
  and no more. It works in the parent's folder or in
  [its own copy](#a-task-in-its-own-copy) of the project. A plain folder works.
  It must be a real path without symbolic links. A child can give part of the work to others, within the [limits in
  Lever Settings](../README.md#delegate), and so can you with the child's ID and
  one of its turns. The child gets the brief, with no parent messages, desktop shares or
  desktop context. See the [verified harnesses](../../docs/development/lever-plan.md#what-works-today).

  Your own request shows no card. If a child there could only read and you
  gave no `--access`, Lever sends nothing, says why and names an access to ask
  for. Repeat the command with it to go on.

  Everything else is optional:

  | Option | What it asks for |
  | --- | --- |
  | `--access files-only` | A child that reads files and runs no commands |
  | `--access commands` | One that also runs offline commands that change nothing, such as Git |
  | `--access commands-with-scratch` | One that can also write private temporary files, such as test output |
  | `--access parent` | The parent's access, or a refusal |
  | `--copy FROM`, `--exclude PATH`, `--branch NAME`, `--compare-with COMMIT` | [Its own copy of the project](#a-task-in-its-own-copy), or `--copy none` for the parent's folder |
  | `--role NAME` | Instructions from one of the roles in `targets` |
  | `--child ID` | The next step in an idle child of this parent |
  | `--messages on` or `off` | Keep a returning read-only teammate’s message setting |
  | `--context TEXT` | Text to go with the brief |
  | `--file PATH` | A file or folder you expect the child to change. This sets no limit. Repeat it for each |
  | `--done-when TEXT`, `--stop-when TEXT` | [The result you need, or where to stop](../README.md#assignment-conditions) |
  | `--deadline UTC` | [Delivery time](../README.md#time-and-limits), such as `2030-06-01T18:00:00Z`. Work can continue afterward. |
  | `--purpose TEXT` | A label for the task |
  | `--key KEY` | The same task again, after a lost connection |

  Lever refuses an access the harness can't give exactly. The Model provider
  can still receive file contents. A condition takes up to 4 KiB of text. The
  full message, with any selected text and formatting, must fit in 64 KiB.

  A direct request counts as asking under each delegation preference.
  Harness and project limits still apply. The terminal gives one task
  per command, so it has no option for an order. Up to three attached children
  can work for the parent at once. The Agent can [give a group](../README.md#the-agents-task-tools)
  in one request, let its members exchange messages and hear of [each result or
  of the whole group](../README.md#when-results-return). `tasks` says which
  while the group works. When Lever tells a working Agent that a task ended, the
  turn shows `[update] Lever told the Agent: …` where it happened.

  The client prints a retry key on standard error before it sends the
  request. On a lost connection, repeat the command with `--key KEY`
  and keep everything else unchanged. The key identifies the same
  task on that turn, even after a restart. Use a new key for a new task.
  Exit status 0 means Lever saved the assignment. The reply names the task,
  the access its child has and any file that
  [another thread may change too](../README.md#overlapping-edits). If the
  [project is full](../README.md#waiting-for-a-project-place), a new task
  gets an ID and waits without a child. It still takes a place under its
  parent. While Lever makes and checks its copy, repeating the command
  with the same key shows **Preparing its copy**. If the place fills again,
  the reply shows the project limit. Check `crowbar-agent tasks THREAD` for
  the child once it starts. Continuing an existing child needs a project
  place right away.

  Open the child with the printed `--resume` command to follow it, answer it
  or read the whole answer. Its first message is marked `[Brief]`. The parent
  can continue meanwhile. While the child works, `tasks` shows whether the
  parent is working, waiting for you or waiting for results. When the parent is
  free and your queued messages are done, it gets a turn with the result.
  `--resume` shows `[Results for turn 2]` above its answer. The parent gets up
  to 4,096 bytes of a successful answer. A parent Stop or archive cancels a
  pending return. A restart holds any result still waiting. Look for
  `(result on hold)` in `--list`, even on a delegate whose own task ended.
  Run `crowbar-agent tasks THREAD` on that thread for the commands to resume
  the work or return the results.

  To continue the same conversation, use `--child ID` with the same folder,
  harness, Model and effort. The child remembers its own earlier messages,
  keeps the access it has and stays in the folder or copy it works in. Each task
  keeps its own answer and link to the assigned turn. Leave the option out for a
  fresh child. To resume a teammate, use the same parent and project, and
  repeat the same `--role`. The **Return** line in `targets` gives the flags
  to use. It also shows the mode an ordinary teammate will keep. Leave
  `--access` out in this case. An explicit `--access parent` requires
  the child to match the parent even if the child has less access.
  A read-only teammate keeps its message setting. Include
  `--messages on` when the line shows it. For a reviewer whose ID is
  `t-child`, run

  ```sh
  crowbar-agent delegate t-example 2 --harness codex --model gpt-5.5 --effort high --role reviewer --child t-child 'Also check the count after a restart.'
  ```

  Use `--stop CHILD` to stop it. Files it already changed stay as they are.

  <a id="a-task-in-its-own-copy"></a>

  **In its own copy.** Without `--copy` the child works in the parent's folder,
  unless [Lever chooses a copy](../README.md#where-a-delegate-works). `--copy`
  takes the same starting points as [`launch`](#using-it), and `--exclude` and
  `--branch` mean the same. `--compare-with` takes the full ID of a commit that
  the child should compare the work with, such as the one
  `git merge-base main HEAD` prints.

  ```sh
  crowbar-agent delegate t-example 2 --harness codex --model gpt-5.5 --effort high \
    --copy current --compare-with "$(git merge-base main HEAD)" 'Review the change and run its tests.'
  ```

  For a saved draft, use `--copy before=t-example:1` without
  `--compare-with`. The recovery point must be for the folder the parent
  would copy. The receipt names the chosen thread and turn.

  Standard error says `Preparing a copy of /work/Book. Ctrl-C cancels.` while
  Lever copies. Ctrl-C then leaves no task and no copy, and the same `--key`
  works again. The reply's first line ends in `own copy`. Below are its path and
  branch, why Lever chose it if it did, and what was left out. If Lever chooses
  the copy, the client can’t tell before the reply. After two seconds it says
  `Lever is still preparing the task. Ctrl-C cancels.`

  If the copy can't be made, nothing is sent and the client says
  [why](../README.md#what-refuses-a-copy). Use `--exclude PATH` to leave out
  part of a large folder, or `--copy none` to share the parent's folder.
  `--exclude` goes with `--copy`, so if Lever chose the copy, use
  `--copy current --exclude PATH`. A child with read-only access gets no copy.

  With `--child ID`, omit `--copy` to leave the files alone. To check a fix
  in that child's Git copy, add `--copy commit=SHA` with a full local commit
  ID and no other copy options. The child keeps its ignored build output.
  `git diff lever-previous lever-start --` shows what changed since the last
  revision. If the first task used `--compare-with`,
  `git diff lever-base lever-start --` shows the whole change. Lever refuses
  a copy with edits or commits of its own. Omit `--child` to start a fresh
  conversation in a new copy.

  The work stays in the copy until you or the parent [brings it
  over](../README.md#where-a-delegate-works). Lever keeps the copy by
  default, and `tasks` shows its path.

  **In a system copy.** Use `--copy system` for a fresh local assignment
  allowed to edit. For example,

  ```sh
  crowbar-agent delegate t-example 2 --harness codex --model gpt-5.5 --effort high \
    --copy system 'Try a new welcome message in /etc/motd and show me the difference.'
  ```

  The child gets a read-only session and [three tools for its own system
  copy](../README.md#system-experiments). Only your separate yes can apply
  files. `tasks` gives the copy ID, owner, state and what took effect.
  After Stop or restart, check `crowbar system-copy applied` for an
  interrupted application. Undo can restore matching files. Programs may
  have acted on them already. Resume only an experiment whose brief
  was never sent. Otherwise, return the saved results. Even if you delete
  the child, use `crowbar system-copy list` to check what remains,
  `crowbar system-copy changes ID` to review the copy and
  `crowbar system-copy discard ID` to remove it. Applying a selection
  from a retained experiment still needs your own yes.

  <a id="comparing-versions"></a>

- **Compare versions.** Give two or three briefs, one per version. The
  [alternatives](../README.md#trying-alternatives) need room to start
  together. Each gets its own writable copy and workspace. In a repository
  or an ordinary folder, Lever checks that they have the same starting
  files. In a repository each copy gets its own branch. Leave out `--branch`.
  Use `--copy current --exclude PATH` to omit a path from all of them.

  ```sh
  crowbar-agent alternatives t-book 2 --harness work --model work/one --effort high \
    --key endings 'End at the harbor.' 'Give the last ferry time.' 'Invite the reader back.'
  ```

  Use the IDs in the receipt or `crowbar-agent tasks t-book`. Compare the
  answers, files and outcomes. Open one thread to read the full evidence
  or ask for another pass. Compare again after it finishes. Lever allows
  20 seconds per version to check the files. Rebuilding ignored output
  leaves your choice current. This includes new `target` and
  `node_modules` folders in ordinary copies. A later ignore rule can’t
  hide changes to files present at the start. If work was interrupted,
  you can choose a successful later pass in that child while the group
  stays on hold. You can compare its changes for the goal. Resolve the
  group before removing the copy.

  ```sh
  crowbar-agent versions t-book g-endings
  crowbar-agent --resume t-practical 'Keep the last sentence about the tide.'
  crowbar-agent versions t-book g-endings
  ```

  Copy the command after **Review**, replacing `TASK` with the task ID
  for each version to keep in your choice. For example, with the returned
  digest in `REVIEW`, choose two together.

  ```sh
  crowbar-agent versions t-book g-endings --review "$REVIEW" --choose task-quiet --choose task-practical
  ```

  This saves the choice for later. The project and every copy stay as
  they are. With a fresh review, use `--clear` in place of all the
  `--choose` options to clear the choice.

  For a goal, `crowbar-agent project Book --status` gives the
  `versions` command for up to eight groups, separately from the latest
  tasks. Find earlier groups in the project conversation. Check the
  current goal revision and each copy’s latest turn. After a correction
  or a change to a chosen copy, run `versions` again and choose the
  whole set for the current instructions. A failed or unavailable version
  stays unselected. After Stop or Finish the recorded choice still shows
  the turn and goal revision you chose. Visiting a workspace needs a display.
  Reading a thread, revising it, choosing and combining files all work in
  the terminal.

  **Compare chosen changes** prints the
  [integration command](#keeping-changes-from-copies) with those copy
  IDs, the goal and the expected revision. **Version** shows the first
  12 characters of the full revision in **Chosen files**. Add `--keep`
  for each change to preview. Stop there to keep the project untouched.
  After applying, use `integration` to check the result in the project
  and `project Book --status` to see the evidence at the goal.

  For a thread you made independent, select its copy separately with
  `crowbar-agent integrate Book COPY --for-goal GOAL --expect REV`.
  To discard a finished alternative, run
  `crowbar-agent remove-copy PROJECT COPY` and review the files.
  Unique work needs a separate confirmation.
- **[Move a parent](../README.md#moving-a-parent).** While a child works,
  wait for the parent to finish its turn. Use
  `crowbar-agent --resume PARENT --model MODEL` for another Model on the
  same harness. To change harness, run
  `crowbar-agent --resume PARENT --harness ID --model MODEL`. If asked,
  choose access with `crowbar-agent --resume PARENT --mode MODE`.
  Send the parent a message to continue, or select the original harness
  and Model to cancel. Children keep working in the same folder. Answer
  each question in the child that asked. The new parent session gets
  progress and available answers only after Lever checks its access.
- **[Read a task discussion](../README.md#task-messages).** Use
  `crowbar-agent tasks PARENT` to read group and direct messages together.
  While watching the parent, each new message appears on standard error
  with its group ID. **Question for parent** and **Parent’s answer**
  need no action from you. For **Waiting for you**, use
  `crowbar-agent --resume CHILD` with the thread ID on that task. Read
  the question and decide there. To return, use `crowbar-agent --resume PARENT`.
  Too many messages or a reply loop closes the discussion. The listed
  `crowbar-agent stop-group PARENT GROUP` command ends unfinished work.
- **Effort.** `crowbar-agent efforts M` lists the effort levels of a Model,
  checked in the current folder, and says when it has none. Like `models`,
  it can take `--harness ID`. `--resume ID --effort E` sets a thread's effort
  from its next turn. For a new thread, Lever uses a compatible starting
  choice or the Model's own default.
- **Switches.** `crowbar-agent switches M` lists what a Model has to turn on
  or off apart from its effort, such as `fast`, with what each costs.
  `--resume ID --switch NAME=on` sets one for a thread from its next turn.
  Starting a thread, or opening one with `--resume ID`, names those that are
  on. `crowbar-agent launch` names them in its summary.
- **Commands and skills.** `crowbar-agent commands --resume ID` lists the
  commands a thread offers. The list shows tokens used and remaining
  beside `/context` or `/compact` when the harness reports them.
  Read the list without sending a message. To
  pick a skill, include its `$name` in the message. At a shell prompt,
  single-quote the message so the shell leaves the name intact, as in
  `crowbar-agent --resume ID 'Use $check on this change'`.
- **Codex controls.** Use these in the thread or send one as a message, as
  in `crowbar-agent --resume ID /compact`. Each control depends on what
  Codex offers. `/context` shows the last reported token use in this thread.
  `/limits` shows account usage and reset times when available. `/compact`
  asks Codex to summarize its context and keeps Lever’s record intact.
  `/plan on` and `/plan off` switch planning independently of access.
  `/fast on` and `/fast off` set the same switch as `--switch fast=on` and
  `fast=off`, for a Model that supports Fast. It is off until you turn it on,
  even when the Codex settings ask for a fast speed. Fast can use more
  credits.
- **Waits.** `crowbar-agent waits` lists every wait that outlasts its turn,
  each with its ID, its thread, what it waits on and how it stands. It
  shows holds, events that came and when a schedule comes next. The full
  note, when present, follows on indented lines. `crowbar-agent end-wait W` ends
  one. Your next message in the terminal or drawer lifts the hold
  from stopping the thread. Waits held for a stopped goal stay held
  even after Resume. End the old wait and ask for a new one.
  Claude Code jobs in the same thread share one ID. The list shows
  each job's next local time when known and when a repeating job expires.
  Stopping the thread or restarting Lever ends all Claude Code jobs in
  this thread. Ending their group leaves saved waits alone. If other work is using the process,
  wait for it to finish or stop the whole thread. Ask the Agent to use
  `set_wait` for reminders that need to survive a restart.

- **A request waits for the person.** In Ask first, a thread asks before it
  runs a command or edits a file. The request goes to standard error with the
  exact command, or the file and the change as lines that begin `-` and `+`.
  When a choice carries a warning, the terminal prints the warning under
  that choice before asking for an answer.
  On a terminal, the client asks for the answer there, from those the request
  offers (`once`, `always`, `no`). Down a pipe, it says how to answer from
  another terminal: `crowbar-agent --resume ID --answer R once`. The request
  waits with no time limit, Ctrl-C stops the turn and withdraws it, and
  `--list` shows its thread as `(waiting for you)`. Requests that wait at once
  are asked for one at a time, each when Lever has the answer to the one
  before. Those that wait when a thread is resumed are asked again, and one
  that comes while the prompt waits, as after its turn, is asked for there.
  A turn that ends while a request waits leaves it to be answered first, and
  a turn another client begins meanwhile is shown. Ctrl-C there turns down
  the request asked for by stopping its own turn, says how to answer any
  other that waits outside that turn, and brings the prompt back, after a
  turn being followed ends. Otherwise the prompt comes back once nothing
  waits.
- **A thread for the Agent to read.** When the Agent asks for one of your
  threads, the terminal lists up to nine, the most recent first. Type words
  from a title or project to search, a number from the latest list to allow
  that thread or `no`. The Agent's words can start the search. A line then
  says how many threads match, and Enter on an empty line clears it.
  A `*` marks a thread written with another harness or Model, and the line
  below names the one that will receive its text. Down a pipe, choose in
  the drawer or pass the ID:
  `--resume ID --answer R '{"thread":"t-51c79fa368ab"}'`. The settled
  request prints the command that ends the access before the turn does.
- **External credentials.** On a terminal, `crowbar-agent --resume ID`
  shows the service, purpose and any sign-in link. The terminal hides
  input for fields marked hidden. Enter skips an optional field. Ctrl-D
  declines the whole request. Never type a password into chat or give
  one to `--answer`. When a private request arrives on a pipe, the client
  stops reading the pipe and leaves the answer to another client.
  The first answer settles the request everywhere. If it arrives while
  you type, press Enter to discard the rest of the line. The request
  expires within the turn. Supplied files last at most 24 hours.
- **Questions.** On a terminal, enter the number of a choice, a list of
  numbers such as `1,3` when several are allowed, or a custom answer.
  Enter `no` to skip all the questions in a request that offers Skip.
  The thread shows each question with its answer or marks the group as
  skipped. If an older thread kept only a summary, it follows the questions.
  For Antigravity, an unanswered
  form closes with its tool or turn. With piped input, use the drawer or
  resume the thread in a terminal to answer the questions interactively.
- **Modes.** Run `crowbar-agent modes --harness ID` in the working folder to
  see which modes the instance offers. Use an ID from that list with
  `--mode MODE` to start a thread or `--resume ID --mode MODE` to change
  its access for the next turn. To set the starting mode for all harnesses,
  run `crowbar-agent default-mode auto`, `ask-first` or `full-access`.
  With no choice made, Claude Code, Codex and Antigravity start in Auto
  and other ACP programs in Ask first. OpenCode has no Auto and starts
  in Full access both by default and when you choose Auto.
  Until Lever checks the home folder, `default-mode` and `status` explain
  how Codex uses `config.toml` when set and otherwise starts in Auto.
- **Codex access.** Read only can still run commands. Workspace write may
  include temporary folders. **Auto** (`--mode workspace-write+automatic`)
  lets Codex write in the workspace and temporary folders, restricts the
  network and sends requests for more access to the Codex reviewer.
  Full access permits writes anywhere your
  account can write and allows network access. Check the description for
  each mode's network and approval rules. Lever takes the first choice
  that applies, in order from the thread, project, remembered choice for
  this instance, Lever Settings, `config.toml` and the built-in default.
  Ask first selects Read only with requests reviewed by you. To set a starting
  mode for a specific instance, use
  `crowbar-agent default-start --harness ID --mode read-only`. A choice
  for one thread takes precedence. Codex policy still applies.
  Choose access before continuing a thread discovered from the Codex CLI
  or moving between Codex and another harness. Lever asks for a new choice
  if it cannot keep the previous restrictions. A custom permissions
  profile or additional writable folders can require continuing in Codex.
- **Thread links.** In an answer, a link to another thread reads
  `Check the figures (t-51c79fa368ab)`. To open it, run
  `crowbar-agent --resume t-51c79fa368ab` with the ID from the answer.
  The label comes from the answer. Use `crowbar-agent --list` to check
  the current title. Code examples and the saved transcript keep the
  original Markdown.
- **Searching across projects.** When the Agent
  [searches saved messages](../README.md#search-across-projects), the
  terminal names the harness and Model that receive the text. Unless the
  thread has Full access, answer `once` to allow searches and reads of
  their matches for this turn, or `no` to decline. A `[read]` line links to
  each thread opened. For `[River notes](crowbar-thread://t-51c79fa368ab)`,
  run `crowbar-agent --resume t-51c79fa368ab`. While that search gives the
  Agent access, the next line shows how to take it back.
- **Follow one subagent.** Run `crowbar-agent --resume THREAD` to see the
  commands available for each reader. `crowbar-agent subagent THREAD ID`
  opens just that reader, including its prompt, acts, answers and requests.
  It follows new work until the reader finishes. Ctrl-D or Ctrl-C leaves
  this view and lets the work continue. A workflow lists each reader
  under its group. Completed readers are available after a restart.
- **Step in.** Where supported, type `/stop` to stop that subagent, or
  type a message and press Enter to send it to the subagent alone.
  `[you]` marks a message it took. The view explains unavailable actions.
  To act from another terminal use the printed
  `crowbar-agent stop-subagent THREAD ID RUN` or
  `crowbar-agent steer-subagent THREAD ID RUN "Check the map too."`.
  Copy the current run number. An old one cannot affect later work.
  [Lever](../README.md#stop-subagent-and-steer-subagent) checks each request.
- **The answer is plain text on standard output**, a piece at a time, so it
  reads the same in a terminal and down a pipe. Acts (`[act] ...`), subagents
  (`[subagent] ...`), requests (`[request] ...`), harness moves (`[moved] ...`,
  `[move pending] ...`, `[move failed] ...`), unrecognized updates
  (`[update] ...`), prompts, and errors go to standard error. `--list` notes
  when a thread has subagents, `--resume ID` shows them with their acts and
  answers, and subagents that outlive their turn keep the watch open so their
  requests can be answered right away (or with `--resume ID --answer R A`).
  Ctrl-C then stops them, with exit status 130, and Ctrl-C while a later
  turn works stops that turn and then them. A turn the harness began
  itself after a subagent reported begins with `[the Agent went on after a
  subagent reported]` in place of a message: the line-at-a-time mode follows
  it, and `--resume ID` shows it. A scheduled turn begins with
  `[Claude Code started a scheduled turn]`. When Lever runs `/compact` on an idle
  thread, the turn begins with `[background compaction]`.
  An act that ends after a later turn began is still shown. On a
  terminal, an act that comes in the middle of a line of the answer ends that
  line first. Down a pipe or into a file, nothing is put in the middle of the
  answer. Either way the answer's last line is ended, as any command's is.
- **Nothing a harness says can drive the terminal.** Control characters in
  answers, acts, notes, and errors are shown as their Unicode pictures (`␛` for
  escape) and do nothing. Line ends and tabs stay, and carriage returns are
  dropped.
- **A message from another thread.** `[From Check the dates · turn 4]`
  names the thread and turn that sent the message. This also appears on
  a message waiting behind a turn, one taken into a turn and the first
  message of a thread the Agent launched. Resuming the thread shows the
  same title even after the sender is gone.
- **A message while the Agent works.** `crowbar-agent --resume ID "<request>"`
  sent while the thread works on a turn is taken into that turn where its
  harness can steer one. Lever has the message at once. The client says that the
  Agent reads it when the current step ends, waits for that, says so on standard
  error, and writes the rest of the turn's answer, with the message as `>
  <request>` where the Agent took it. It waits no longer than the turn. Ctrl-C
  leaves the message with the Agent, and `--resume ID` shows what became of it.
  Every client that follows the turn shows it there, and `--resume ID` shows it
  there in the record. Where the harness cannot take a message into a turn under
  way, or did not take this one, the message waits and goes as its own turn when
  the turns before it end, and the client follows that turn. Ctrl-C while it
  waits takes it back, as `crowbar-agent --resume ID --unqueue Q` does from
  another terminal. A client that follows the thread shows it as `[waiting]
  <request>`, with how to take it back, or as `[read when the current step ends]
  <request>` while the harness has it, and a Stop of the turn before it drops
  it: `[not sent] <request>`, here and in `--resume ID`. When Codex or
  Antigravity leaves delivery in doubt, the client says so and exits with status
  1, and `--resume ID` shows `[delivery uncertain, no retry]`. Check the answer
  before sending that message again. The line-at-a-time mode takes no message
  while a turn works.
- **A message without an answer.** When a turn fails or is interrupted, the
  client says why where Lever [knows the cause](../README.md#the-harness), with
  the harness's own words, and exits with status 1. If the harness needs a
  sign-in that Lever offers, it gives the `login` command for that instance. `crowbar-agent
  retry THREAD` then [sends the same message
  again](../README.md#sending-a-message-again). `--resume ID` shows the
  command too. In the line-at-a-time mode, `/retry` is always this command and
  is never sent as a message. If the turn did something, or Lever is still
  checking whether it did, the client says so and goes on only after you type
  `yes`. It also suggests a message that continues instead. It says when Shares
  are left out. A message that waits behind such a turn may
  [wait for you](../README.md#sending-a-message-again), and so may the result
  of an assignment. The client then says why, and what lets it go.
- **At a usage limit.** The client shows the account's reset in local
  time when the harness reports it. Choose `retry THREAD --at-reset`
  to send once at that time. When a retry is pending the client shows
  how to cancel it. `crowbar-agent waits` lists the retry and
  `crowbar-agent end-wait W` cancels it. Stop holds the retry,
  even across a restart. A new message cancels it. Another wait or a
  job in the session also cancels it if it starts a turn first.
  To choose the reset again, cancel the held retry. Each refusal
  needs a fresh choice.
  If you declined a request for the chosen goal, the client explains
  why you cannot schedule a retry. Without a reset you can still
  retry now. To move the thread, choose a signed-in harness the
  client lists for this folder and access.
  If this thread has Claude Code jobs, stop them or wait for them to finish.
  Use `retry THREAD --harness ID`. Add `--model M` to choose its Model.
  The client asks about repeated work first, then asks you to confirm
  the destination. It uses its own plan and resumes the session if the
  two instances share it. Otherwise it gets a shortened history.
  In line-at-a-time mode, use `/retry --at-reset` or
  `/retry --harness ID [--model M]`. A message that names a delegate
  needs an ordinary retry to check its folder and access. A child or
  side thread that depends on a parent stays on its harness. A read-only
  child keeps its session even after you make it independent. These
  messages offer only an ordinary retry.
- **A thread starts with its first message**, in the terminal's current working
  directory. `crowbar-agent` with no argument asks for a line, sends it, writes
  the answer, and asks again. Press Enter to send a line. Ctrl-D on an
  empty line leaves. If the input ends before Enter, the unfinished line
  is discarded. A turn another client began, or one that was working when
  the thread was resumed, goes on.
- **Ctrl-C stops the turn** the Agent is working on, and the client waits for
  the turn to end (a second Ctrl-C leaves immediately). Between turns, Ctrl-C
  leaves. `--stop ID` asks Lever to stop the thread from another terminal
  and returns immediately. `--list` and `--resume ID` show how the turn ended.
- **A command can keep running after the answer.** Open the thread with
  `crowbar-agent --resume ID`. Each background command or server shows a
  [`crowbar-agent stop-command THREAD ACT`](../README.md#stop-command)
  line with its own IDs. Run that line to stop just that command. Other
  commands and reminders carry on. The result appears on the turn that
  started the command.
- **A client that goes away stops nothing.** When its terminal closes or its
  SSH connection drops, the turn goes on in Lever. `--list` shows it as
  `(working)`, `--resume ID` picks it up, and `--stop ID` or Ctrl-C stops it.
- **A client that falls behind is let go, and the turn goes on.** Lever does
  not hold the Agent back for a terminal that stops reading, as one paused
  with Ctrl-S or Ctrl-Z during a long answer does. Once more than 4 MiB of
  events wait for it, over and above the longest one, Lever sends the client
  a last frame and closes the connection (`lever/README.md`, the `closed`
  event). The client then says
  that the thread goes on working, with the `--resume ID` that picks it up,
  and exits with status 75.
- **`status`, `home`, `harnesses`, `default-start`, `modes`, `models`, `tasks`, `retry`, `promote`, `targets`, `delegate`, `efforts`, `commands`,
  `free-models`, `default-mode`, and `login` are commands only as the first
  word.** A request that starts with one goes in quotes with the rest of
  it, or after `--`: `crowbar-agent -- status of my disk`.

| Exit status | When |
| --- | --- |
| 0 | The turn was answered, or the command was carried out |
| 1 | The Agent gave no answer, the turn was interrupted, no harness is available, Lever refused the request, or Lever is not reachable |
| 2 | The command line asks for nothing the client does |
| 75 | Lever let the client go for falling behind, and the turn goes on: `--resume ID` picks it up |
| 130 | Ctrl-C stopped the turn or left while waiting on Lever |

## Paired machines

Use `crowbar-agent fleet --help` for the commands. On the machine with a
thread, run `crowbar-agent fleet offer NAME IP:PORT`. On the other machine,
run `crowbar-agent fleet pair NAME IP:PORT` with its own name and the
address from the offer. Enter the code at the hidden prompt. Compare both
public IDs and type `yes` on each terminal only when they match.

`crowbar-agent fleet list` shows the full IDs. Choose the other machine's
ID for each operation. On the owner, `crowbar-agent fleet route ID THREAD
IP:PORT` opens a route until Ctrl+C. At the other terminal,
`crowbar-agent fleet check ID IP:PORT` verifies the owner and
`crowbar-agent fleet answer ID IP:PORT` asks for one waiting question.
`crowbar-agent fleet remove ID` revokes trust here. See the
[fleet guide](../fleet.md) for cancellation, reconnecting and the decisions
that stay on their own machine.

For [read-only work](../fleet-tasks.md), open
`crowbar-agent fleet accept ID THREAD IP:PORT` on the destination.
On the parent machine run
`crowbar-agent fleet handoffs PARENT ID IP:PORT THREAD` with its
verified address and thread. Keep both terminals open. The Agent in
the parent can propose one brief at a time. Review each one in the parent
before sending. The open route follows results and Stop. Reopening it
checks existing work without resending a brief. Use `fleet decide` for
an ordinary question. Protected decisions stay on the owning machine.

For [paired threads](../paired-threads.md), use `fleet share-threads ID
IP:PORT` on the owner and `fleet connect ID IP:PORT` on the visitor.
`fleet all` includes every paired machine, offline rows and No project.
`fleet read ID THREAD` reads on the owner. To move a local thread, open
the destination route with `--accept-moves`, then run `fleet move THREAD
ID` here. Check the IDs and type `yes` at the prompt. After a disconnect
check `fleet all` here. Repeat the same move to recover its receipt.
`fleet remove ID` lists any pending moves to that peer before asking to
discard their deliveries. The destination may already have the threads.
After removal, `--delete THREAD` asks separately before deleting an
unconfirmed move's read-only archive here.

For [linked projects](../linked-projects.md), the owner opens
`crowbar-agent fleet share-project ID PROJECT IP:PORT`. On the visitor,
use `fleet inspect ID IP:PORT` to check the folder, then
`fleet link LOCAL ID IP:PORT PROJECT` in a terminal. Compare the machine
ID, project ID, folder path and folder ID again. Wait for the prompt
and type `yes` only if they match the folder you reviewed. The command
ignores earlier input and refuses piped confirmation. Use `fleet threads LOCAL ID`
to see shared threads and `fleet launch LOCAL ID KEY MESSAGE` to start
another. The receipt gives the command to reopen it on the owner.
Use `fleet resolve LOCAL ID KEY` if the connection drops. A project
link is separate from an ordinary question route.

To [send part of a project goal](../fleet-tasks.md#send-part-of-a-project-goal),
run `crowbar-agent project LOCAL --status` and check the current revision.
The owner offers a thread with `fleet accept`. Use its address with
`crowbar-agent fleet goal-targets LOCAL ID IP:PORT`, review the target
and limits, then run
`crowbar-agent fleet assign-goal LOCAL ID IP:PORT TARGET GOAL REV KEY INSTANCE MODEL EFFORT ACCESS BRIEF`.
The task ID belongs to the originating conversation. If delivery is
unconfirmed, check `crowbar-agent fleet receipt PARENT TASK IP:PORT`
first. It cannot start or stop work. `crowbar-agent tasks PARENT` shows
the recovery commands. Use `fleet sync PARENT TASK IP:PORT` to retry
delivery. Retrying may start work if it never arrived. If contact failed
while requesting Stop, repeat `fleet stop PARENT TASK IP:PORT`. Use Sync
to follow up only when the task says **Stop requested**. The assigned
machine keeps its files and owns the check. A new pairing cannot confirm
old work.

For [definitions in the Agent's home](../fleet-home.md), choose the saved
paths with `crowbar-agent fleet share-home ID IP:PORT PATH...`. On the
receiving machine, use `fleet inspect-home ID IP:PORT` to list the offer
and `fleet sync-home ID IP:PORT [--project LOCAL] [PATH...]` to compare
and save one change at a time. Share a recorded deletion with
`--removed PATH`. Omitting a path never deletes it.

## Personal instructions and skills

Save instructions, skills, roles, teams and [project preferences](../linked-projects.md#carry-reviewed-definitions)
in the [Agent's home](../README.md#personal-instructions-and-skills).
The first save creates a private Git repository at `~/.crowbar-agent`.
Keep credentials and private machine details out of the text. Git keeps
the earlier versions after you remove a file.

```sh
printf '%s\n' 'Check the examples.' | crowbar-agent home edit global/instructions/style.md
crowbar-agent home edit global/skills/check/SKILL.md < SKILL.md
crowbar-agent home edit project/p-a/roles/reviewer.md < reviewer.md
crowbar-agent home edit global/teams/second-look.json < second-look.json
crowbar-agent home list
crowbar-agent home read global/instructions/style.md > draft.md
```

`read` writes the file to standard output and the revision to standard
error. Edit the draft outside the Agent's home. For the following commands,
use the full commit ID you read for `REV` and a version you want to restore
for `OLD`.

```sh
crowbar-agent home edit global/instructions/style.md --expect REV < draft.md
crowbar-agent home history global/instructions/style.md
crowbar-agent home read global/instructions/style.md --at OLD
crowbar-agent home recover global/instructions/style.md OLD --expect REV
crowbar-agent home remove global/instructions/style.md --expect REV
crowbar-agent home recover global/instructions/style.md OLD
```

Each save prints its revision. Use that revision for the next change.
If the file changed, read it again and compare it with your draft. If
you made edits directly in the checkout, review them in Git before saving.
`history` shows how to ask for older versions when there are more.

Replace `global` with `machine/ID`, `harness/ID` or `project/ID` to limit
a definition to that scope. Pick a short machine label and set it as
`machine` in [`lever.json`](../README.md#harness-instances-and-settings-file).
Find the instance and project IDs with the first two commands below.

```sh
crowbar-agent harnesses
crowbar-agent home projects
crowbar-agent home resolve --machine desk --harness one --project p-a
```

`resolve` shows which personal files apply. When the same kind and name
appear more than once, the project wins, followed by the harness, machine
and global scopes. The other paths show whether the text matches or
conflicts. Omit a flag to leave out that scope. Append `--json` to any
definition command to read its result as JSON. These commands do not
start a thread, edit repository guidance or change a harness's access.
Saved instructions and personal skills reach a thread
[when its harness starts](../README.md#what-a-session-is-given). Codex,
Claude Code and OpenCode get each applicable skill's name and description
and can ask Lever for that version. To distinguish it from a repository
skill with the same name, say “Use my personal check skill.” Removing a
skill affects the next start. Antigravity and generic ACP commands have
no channel for this list.

## Generating and editing images

Use `crowbar-agent capability-status` (also `crowbar-agent capabilities`)
to see the selected image generator,
configured Providers and any reason generation is unavailable. Choose a
Provider and Model in Lever Settings or pass `--provider` and `--model` for
one request. Off blocks requests even with an override.

```sh
crowbar-agent generate-image --aspect-ratio 16:9 --output coast.png "A rocky coast at dusk"
crowbar-agent generate-image --reference coast.png "Make it a snowy morning"
```

These commands run without a chat thread. Before sending, the terminal
shows the destination and the reference paths. Each `--reference` shares
one local image with that destination. Use up to four. `--output` must
name a new file. Omit it to let Lever keep the image in private storage.
Press Ctrl-C to request cancellation. The image may already be saved if
publication has started. Use `--json` for machine-readable results on
standard output. See [Lever's image contract](../README.md#generate-image-and-cancel-capability)
for size presets, limits and result fields.

## Finding Lever

The client connects to `crowbar-lever/person` in the person's runtime
directory: `$XDG_RUNTIME_DIR`, or `/run/user/<user ID>` where that is not set,
as on a console or over SSH. It never starts Lever or a harness.

## Build and test

```sh
cargo test --locked -p crowbar-agent -p crowbar-lever
```

`src/` holds unit tests of the command line and connection handling (framing
tests live in `libs/crowbar-ipc` and wire-protocol tests in
`libs/crowbar-protocol`). The tests of the client as a program are a test
target of Lever's package,
[`../tests/terminal_client.rs`](../tests/terminal_client.rs): they run it
against `crowbar-lever` and `crowbar-stub-harness` over a real person socket,
and verify every message documented in `lever/README.md`. They are a program
of their own, and they wait for the clients they start. The tests that run
Lever's service in the test process are another program
([`../tests/in_process/`](../tests/in_process/)), because that service takes
every child of its process that has ended. `crowbar-lever` takes this
crate as a dev-dependency and builds the client for those tests as its example
[`terminal-client`](../examples/terminal-client.rs), so
`cargo test -p crowbar-lever` builds every program they start. A run that
names the one test target (`--test terminal_client`) needs both examples
built first. Use `cargo build --locked --profile test -p crowbar-lever --examples`
or put a filter [after `--`](../README.md#build-and-test) on the full run.

| Path | Contents |
| --- | --- |
| `src/lib.rs` | The command line, as the library's one function, `run` |
| `src/main.rs` | The `crowbar-agent` program, which calls `run` |
| `src/cli.rs` | The arguments read into a command, and the usage text |
| `src/connection.rs` | The connection, and waiting on Lever, the terminal, and Ctrl-C at once |
| `src/talk.rs` | Interactive session driver: turns, resuming, watching live events, and the REPL |
| `src/render.rs` | Terminal output formatting and shared thread/subagent event rendering |
| `src/notes.rs` | Prints, keeps, corrects and forgets project notes, and asks about one the Agent suggests |
| `src/commands.rs` | One-shot administrative subcommands (status, list, models, efforts, modes, projects, stop, lifecycle) |
| `src/onboarding.rs` | Harness sign-in, access display and first-run Model choice |
| `src/ended.rs` | How a turn ended, as the exit status says it |
| `src/sys.rs` | Kernel calls std does not offer, and all of the client's `unsafe` code |

Archive hides a thread from `--list` while keeping its record readable with
`--resume ID`. Delete requires the thread to finish or stop first. It removes
Lever's record and requests harness session deletion; when the harness cannot
delete sessions, the client prints that its copy may remain. When the thread
has windows on your workspaces, both print which must close first and exit with
an error. Lever goes on if they close within a minute and you cancel nothing.
Later, run the command again. To end them anyway or keep the thread, use the
drawer.
