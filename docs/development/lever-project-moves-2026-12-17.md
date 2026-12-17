# Moving a conversation and finding a project folder

On 2026-12-17 UTC I ran the [project moves check](../../lab/void/README.md#review-project-moves-and-folder-recovery)
on a fresh build of `d07fbf96b320cdedd20a486d0b76de922c573882`.
It included the project action and copy work above main
`607f44c7d634fd527968318dfad6f806faca6072`. OpenCode used a local scripted
Model in a disposable guest. I checked all 41 passing results and read
the nine numbered captures in order.

## One passage or the whole conversation

In Chapter notes I copied the code block, pressed Ctrl+Shift+M, chose
Edition and picked **Paste excerpt**. In 01 the review showed the full
Manuscript and Edition paths, the effect on history access and the
excerpt “A blue heron”. The focus outline was on **Move conversation**.
I chose **Start fresh there** and typed a question. In 02 the new draft
was in Edition with one quote, “A blue heron”, above the question. The
cursor was at the end of the question. No adjacent sentence and no
attachment came with it, and nothing was sent until I pressed Send.

I returned to Chapter notes, allowed clipboard access and moved the
conversation to Edition. In 03 **Undo move** had focus and named the
original Manuscript subfolder. Undo returned there without restoring
access or sending a message. A second move lost its reply after Lever
saved it. Reconnecting and restarting Lever preserved the thread IDs
and turn counts. In 04 one Chapter notes thread showed its original
text in Edition. The heading shortened the long path. The manuscript
file stayed in place. A link from another thread followed the current
project's history access at each step.

## Missing, renamed and replaced folders

I pressed Ctrl+Shift+P and tried the missing folder again. In 05 the
error wrapped below the three recovery choices. **Try again** kept
focus and no folder was created. I restored the folder, retried, then
renamed it. **Locate folder** led to 06, which showed the saved and new
paths before **Use this location**. In 07 trying again with a different
folder at that path failed with a message to locate the original or
change the folder. In 08 **Change folder** said a different folder had
replaced the original at this path and asked me to confirm. In 09
Chapter notes showed the answers from the moved, renamed and
replacement folders, each reporting the folder it ran in.

Each folder supplied its own instructions. Only the expected instructions
let the scripted Model request `pwd`. I allowed that command once on
each turn and checked its output. Continuation used a bounded handoff.
The review screens showed the full paths and no tooltip covered a
choice. The guest simulated disconnection by renaming a folder.

This run used the dark theme in the docked drawer with a keyboard. It
did not reach the light theme, the separate drawer window, a screen
reader, live inference, physical hardware or a physical drive, and it
measured no timing.
