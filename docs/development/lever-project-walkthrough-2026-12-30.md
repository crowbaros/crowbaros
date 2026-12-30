# From a folded project to a checked result

On December 30, 2026, four questions started from the same project
heading reached four different threads. Two interrupted sends that
reached the Model arrived once each. A check in one delegate’s copy
left the project unverified until the combined chapter passed its own
check in the destination.

This run covers the [project walkthrough](lever-project-issues.md#first-milestone-walkthrough)
and the local copy check for [#1046](https://github.com/crowbaros/crowbaros/issues/1046).
It used a fresh build of `b96c318745` on `main`, based on `4fcc419f4e`,
with scripted answers and synthetic projects. Each route got a fresh
guest. The shell, Fulcrum, Lever, the terminal client and the launcher
matched the same build in all four.

```sh
python3 lab/void/desktop_check.py --only delegate-copies,drawer,drafts,project-history
```

| Route | Checks passed | Numbered drawer captures inspected |
| --- | ---: | ---: |
| delegate-copies | 69 | 23 |
| drawer | 142 | 61 |
| drafts | 27 | 10 |
| project-history | 29 | 4 |

The counts come from each route’s `results.json`. The desktop logs
recorded the checks against Lever and the scripted harnesses. I looked
through the numbered captures in order, including the intermediate
steps below.

## Start with a folder

An ordinary question ran at home under **No project**. Opening the
CrowbarOS repository, a folder and its alias left the files alone
and started no thread or Model. Two folders named Manuscript had
different paths and remained separate projects.

The **+** beside folded CrowbarOS opened a blank conversation with
the composer ready for typing. I could see the folder, Model and
effort. Switching to Manuscript with an incompatible Model explained
why the message could not go. A missing folder had its own recovery
choice. Escape returned to the draft. Neither refusal sent the text
or created a thread. Back in CrowbarOS the first question reached
the repository Model at high effort.

With that turn still running, Down and Enter in the list and a
pointer click on **+** reached new drafts without unfolding the
project. Each of the four first messages reached the harness exactly
once, with its own history. Unfolding showed all four threads. The
running row had room for both Stop and details. **New thread** outside
the project returned to **No project**.

## Leave work open

Two projects asked for a decision while the drawer was down. The
terminal kept focus. **2 waiting** showed both sources without unfolding
either project. Answering one removed its request and left the other
waiting. Back returned to the draft. When a request disappeared in
the chooser, its row stayed in place. Enter could not answer the next
request by mistake. Escape returned to the draft.

The separate drafts route kept two drafts in Manuscript and one at
home. They had distinct choices of harness, Model and effort. One
carried a quote and a document. After popping out the drawer, docking
it and restarting Lever and the shell, each draft appeared once and
kept its first letter and staged material. Offline edits sent nothing.
Trying to send with a disabled harness left the draft editable.

Three sends at home used three distinct keys. A disconnect before
delivery left the draft editable and ended its clipboard allowance.
The other two cuts fell on either side of the acknowledgement. Each
delivered message made one thread and one first turn. No allowance
returned. The follow-up stayed unsent and both project drafts survived.

## Follow a link

The person saw five threads. The two questions at home could each
see only their own history. A project thread could count itself and
its sibling and read the sibling’s saved answer. A link written by
the Model gave it no access to the other project. Selecting one line
and sharing it sent just that line, leaving both adjacent sentences
out. An overlapping folder made an old reference unusable. Choosing
the same owner restored it. Archiving and deleting the source each
blocked a read, and deletion removed it from the count.

## Choose and check the result

In a repository, two copies proposed different ferry times. The
drawer and terminal offered the same three edits. Cancelling the
preview left the intervening edit and both copies intact and made
no recovery point. Choosing nine from one and the gate from the other
produced **Applied · no project check**. Only the saved command run
in the project verified that chapter. A later edit put the check out
of date. Recovery undid the selection and preserved both later edits,
the Git index and both copies. Removing the copies separately kept
the saved result and its check. Stopping a copy during preparation
delivered no brief and left the project alone.

In an ordinary folder, competing images could not be applied together.
An edit after preview blocked the stale choice. A fresh preview let
the person apply only the selected chapter text and map. A failed
check left the goal open and kept its recovery point. A passing
check covered both files in the folder. A new goal revision needed
another check. The earlier failure remained on record.

## Other checks and limits

Separate shell checks exercised the accessible name of **+**,
Ctrl+Shift+N, the first keystroke, returning to an open draft, links
to a message, and links between parent and delegate. Following a
link kept the draft. Archived, missing and disconnected targets did
not open. The terminal and service checks covered a project subfolder,
ambiguous ownership and the boundary between an assignment and the
project’s history.

The controls and focus were visible in the numbered captures. Long
paths were shortened in the list and long answers continued below
the viewport. Some scripted answers contained the fixture’s raw JSON.
The recovery sequence includes an offline notice while Lever was
stopped. These checks used no hosted Model. They did not measure
latency, cost or sustained activity, or test the separate paired-goal
and competing-version deliveries.
